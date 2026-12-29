//! OCI registry transport.
//!
//! Pulls model artifacts from OCI-compliant container registries.
//! URI format: `oci://registry.example.com/org/repo:tag`
//!
//! Uses the OCI Distribution Spec v2 API:
//! - `GET /v2/<name>/manifests/<reference>`
//! - `GET /v2/<name>/blobs/<digest>`
//!
//! Model card support via OCI Referrers API (distribution-spec 1.1):
//! - `GET /v2/<name>/referrers/<digest>?artifactType=application/vnd.navra.model-card.v1+json`

use super::ModelTransport;
use crate::card::VendorMeta;
use crate::error::HubError;
use crate::uri::ModelUri;

/// Media type for navra model card side artifacts.
pub const MODEL_CARD_ARTIFACT_TYPE: &str = "application/vnd.navra.model-card.v1+json";

/// Transport for OCI container registries.
pub struct OciTransport {
    client: reqwest::Client,
    /// URL scheme for registry requests. Production is always `https`;
    /// tests inject `http` to target a local wiremock server.
    scheme: &'static str,
}

impl OciTransport {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
            scheme: "https",
        }
    }

    /// Create a transport speaking plain HTTP (for wiremock tests).
    #[cfg(test)]
    fn with_http() -> Self {
        Self {
            client: reqwest::Client::new(),
            scheme: "http",
        }
    }
}

impl ModelTransport for OciTransport {
    fn pull<'a>(
        &'a self,
        uri: &'a ModelUri,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, HubError>> + Send + 'a>>
    {
        Box::pin(async move {
            // Parse "registry/org/repo:tag"
            let (name, reference) = parse_oci_ref(&uri.path)?;
            let (registry, repo) = split_name(&name)?;

            // Distribution Spec v2: the registry host owns `/v2/`, the
            // repository path rides under it (konro #1 Phase 2, S1 —
            // this template previously substituted the full `name`
            // where the registry host belongs).
            let manifest_url = format!(
                "{}://{registry}/v2/{repo}/manifests/{reference}",
                self.scheme
            );
            tracing::debug!(url = %manifest_url, "Fetching OCI manifest");

            let resp = self
                .client
                .get(&manifest_url)
                .header("Accept", "application/vnd.oci.image.manifest.v1+json")
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Registry(format!("OCI manifest fetch failed: {e}")))?;

            let manifest: serde_json::Value = resp.json().await?;

            // Find the model layer (largest blob)
            let layers = manifest["layers"]
                .as_array()
                .ok_or_else(|| HubError::Registry("no layers in OCI manifest".to_string()))?;

            let model_layer = layers
                .iter()
                .max_by_key(|l| l["size"].as_u64().unwrap_or(0))
                .ok_or_else(|| HubError::Registry("no model layer found".to_string()))?;

            let digest = model_layer["digest"]
                .as_str()
                .ok_or_else(|| HubError::Registry("layer missing digest".to_string()))?;

            // Fetch blob
            let blob_url = format!("{}://{registry}/v2/{repo}/blobs/{digest}", self.scheme);

            tracing::info!(name = %name, digest = digest, "Pulling OCI blob");

            let blob = self
                .client
                .get(&blob_url)
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Download(format!("OCI blob fetch failed: {e}")))?
                .bytes()
                .await?;

            Ok(blob.to_vec())
        })
    }

    fn metadata<'a>(
        &'a self,
        uri: &'a ModelUri,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<VendorMeta, HubError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let (name, reference) = parse_oci_ref(&uri.path)?;
            let (registry, repo) = split_name(&name)?;

            let meta = VendorMeta {
                source: Some("oci".into()),
                ..Default::default()
            };

            // Fetch manifest to get digest for referrers query
            let manifest_url = format!(
                "{}://{registry}/v2/{repo}/manifests/{reference}",
                self.scheme
            );
            let resp = self
                .client
                .get(&manifest_url)
                .header("Accept", "application/vnd.oci.image.manifest.v1+json")
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Registry(format!("OCI manifest fetch failed: {e}")))?;

            // Get the manifest digest from Docker-Content-Digest header
            let manifest_digest = resp
                .headers()
                .get("docker-content-digest")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());

            // Try OCI Referrers API for model card side artifact
            if let Some(digest) = manifest_digest {
                let referrers_url = format!(
                    "{}://{registry}/v2/{repo}/referrers/{digest}?artifactType={MODEL_CARD_ARTIFACT_TYPE}",
                    self.scheme
                );

                // Best-effort: not all registries support the Referrers API
                if let Ok(resp) = self.client.get(&referrers_url).send().await
                    && resp.status().is_success()
                    && let Ok(index) = resp.json::<serde_json::Value>().await
                    && let Some(manifests) = index["manifests"].as_array()
                    && let Some(card_ref) = manifests.first()
                    && let Some(card_digest) = card_ref["digest"].as_str()
                {
                    // Fetch the card blob
                    let card_url =
                        format!("{}://{registry}/v2/{repo}/blobs/{card_digest}", self.scheme);
                    if let Ok(card_resp) = self.client.get(&card_url).send().await
                        && let Ok(mut card_meta) = card_resp.json::<VendorMeta>().await
                    {
                        // The transport knows the registry class even
                        // when the stored card does not record it; a
                        // card that names its own source keeps it.
                        if card_meta.source.is_none() {
                            card_meta.source = Some("oci".into());
                        }
                        return Ok(card_meta);
                    }
                }
                tracing::debug!(uri = %uri, "No model card referrer found, returning basic metadata");
            }

            Ok(meta)
        })
    }
}

/// Split an OCI name into (registry host, repository path).
/// Input: `quay.io/myorg/mymodel` → (`quay.io`, `myorg/mymodel`)
fn split_name(name: &str) -> Result<(String, String), HubError> {
    let (registry, repo) = name.split_once('/').ok_or_else(|| {
        HubError::InvalidUri(format!("OCI reference needs registry/repo: {name}"))
    })?;
    if repo.is_empty() {
        return Err(HubError::InvalidUri(format!(
            "OCI reference needs registry/repo: {name}"
        )));
    }
    Ok((registry.to_string(), repo.to_string()))
}

/// Parse an OCI reference into (name, reference).
/// Input: `quay.io/org/repo:tag` → (`quay.io/org/repo`, `tag`)
fn parse_oci_ref(path: &str) -> Result<(String, String), HubError> {
    // Split off tag (default: latest)
    let (name, reference) = match path.rsplit_once(':') {
        Some((n, r)) if !n.is_empty() && !r.is_empty() => (n.to_string(), r.to_string()),
        _ => (path.to_string(), "latest".to_string()),
    };

    // Must have at least registry/repo
    if !name.contains('/') {
        return Err(HubError::InvalidUri(format!(
            "OCI reference needs registry/repo: {path}"
        )));
    }

    Ok((name, reference))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Helper: build an OCI URI pointing at a wiremock server.
    /// The server's host:port plays the registry host, exactly the
    /// position the manifest template must place in the authority —
    /// this is what pins the S1 fix (the buggy template put the full
    /// repo path there, and these mocks would 404).
    fn server_uri(server: &MockServer, repo: &str, tag: &str) -> ModelUri {
        let base = server.uri();
        let host = base.strip_prefix("http://").expect("wiremock serves http");
        ModelUri::parse(&format!("oci://{host}/{repo}:{tag}")).unwrap()
    }

    fn manifest_json(digest: &str, size: u64) -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 2,
            "layers": [
                { "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
                  "digest": digest, "size": size },
            ]
        })
    }

    #[test]
    fn parse_oci_ref_with_tag() {
        let (name, reference) = parse_oci_ref("quay.io/myorg/mymodel:v1").unwrap();
        assert_eq!(name, "quay.io/myorg/mymodel");
        assert_eq!(reference, "v1");
    }

    #[test]
    fn parse_oci_ref_default_tag() {
        let (name, reference) = parse_oci_ref("quay.io/myorg/mymodel").unwrap();
        assert_eq!(name, "quay.io/myorg/mymodel");
        assert_eq!(reference, "latest");
    }

    #[test]
    fn parse_oci_ref_no_slash_fails() {
        assert!(parse_oci_ref("justname").is_err());
    }

    #[test]
    fn split_name_registry_and_repo() {
        let (registry, repo) = split_name("quay.io/myorg/mymodel").unwrap();
        assert_eq!(registry, "quay.io");
        assert_eq!(repo, "myorg/mymodel");
    }

    #[test]
    fn split_name_bare_registry_fails() {
        assert!(split_name("quay.io").is_err());
    }

    #[tokio::test]
    async fn pull_fetches_manifest_then_blob_from_registry_host() {
        let server = MockServer::start().await;
        let body = vec![0xABu8; 512];

        Mock::given(method("GET"))
            .and(path("/v2/myorg/mymodel/manifests/v1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(manifest_json(
                "sha256:5f2e0a1b9c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d",
                512,
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/v2/myorg/mymodel/blobs/sha256:5f2e0a1b9c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;

        let transport = OciTransport::with_http();
        let uri = server_uri(&server, "myorg/mymodel", "v1");
        let bytes = transport.pull(&uri).await.unwrap();
        assert_eq!(bytes, body);
    }

    #[tokio::test]
    async fn pull_manifest_404_fails_with_registry_error() {
        let server = MockServer::start().await;

        // No mock mounted: every request 404s. The buggy template
        // requested /myorg/mymodel/v2/<host>/myorg/mymodel/manifests/v1
        // (no such route); the fixed template requests
        // /v2/myorg/mymodel/manifests/v1 — also unmocked here, so this
        // pins the error path AND that no fallback path is hit.
        let transport = OciTransport::with_http();
        let uri = server_uri(&server, "myorg/mymodel", "v1");
        let err = transport.pull(&uri).await.unwrap_err();
        assert!(matches!(err, HubError::Registry(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn metadata_fetches_model_card_referrer() {
        let server = MockServer::start().await;

        let manifest_digest =
            "sha256:1111a1b1c1d1e1f101112131415161718191a1b1c1d1e1f10111213141516171";
        let card_digest = "sha256:2222a2b2c2d2e2f202122232425262728292a2b2c2d2e2f20212223242526272";

        Mock::given(method("GET"))
            .and(path("/v2/myorg/mymodel/manifests/v1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(manifest_json(
                        "sha256:5f2e0a1b9c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d",
                        512,
                    ))
                    .insert_header("docker-content-digest", manifest_digest),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/v2/myorg/mymodel/referrers/{manifest_digest}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "manifests": [
                    { "mediaType": MODEL_CARD_ARTIFACT_TYPE,
                      "digest": card_digest, "size": 128 },
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v2/myorg/mymodel/blobs/{card_digest}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "family": "granite",
                "parameters": "3B",
                "quantization": "Q4_K_M",
                "format": "gguf",
                "tasks": ["text-generation"],
                "license": "Apache-2.0",
            })))
            .mount(&server)
            .await;

        let transport = OciTransport::with_http();
        let uri = server_uri(&server, "myorg/mymodel", "v1");
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.source.as_deref(), Some("oci"));
        assert_eq!(meta.family.as_deref(), Some("granite"));
        assert_eq!(meta.parameters.as_deref(), Some("3B"));
        assert_eq!(meta.license.as_deref(), Some("Apache-2.0"));
    }

    #[tokio::test]
    async fn metadata_without_referrer_returns_basic_meta() {
        let server = MockServer::start().await;

        let manifest_digest =
            "sha256:3333a3b3c3d3e3f303132333435363738393a3b3c3d3e3f30313233343536373";

        Mock::given(method("GET"))
            .and(path("/v2/myorg/mymodel/manifests/v2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(manifest_json(
                        "sha256:5f2e0a1b9c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d",
                        512,
                    ))
                    .insert_header("docker-content-digest", manifest_digest),
            )
            .mount(&server)
            .await;
        // Referrers endpoint unsupported → 404 (best-effort path).
        Mock::given(method("GET"))
            .and(path(format!(
                "/v2/myorg/mymodel/referrers/{manifest_digest}"
            )))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let transport = OciTransport::with_http();
        let uri = server_uri(&server, "myorg/mymodel", "v2");
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.source.as_deref(), Some("oci"));
        assert_eq!(meta.family, None);
    }
}
