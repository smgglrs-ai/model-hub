//! HuggingFace Hub transport.
//!
//! Pulls model files from the HuggingFace Hub API.
//! URI format: `hf://org/repo` or `hf://org/repo/specific-file.gguf`
//!
//! When no specific file is given, looks for the first GGUF file
//! in the repository.
//!
//! Metadata extraction: parses the HuggingFace model info API for
//! pipeline_tag, tags, license, languages, and model card content.
//!
//! Downloads are streamed to disk in 64KB chunks to avoid OOM on
//! multi-GB model files.
//!
//! Big-model pulls use [`HuggingFaceTransport::pull_to_file_resumable`]:
//! it resumes from a partial file via HTTP `Range` requests and keeps
//! the partial on failure, so hours-class downloads survive transient
//! network errors without restarting. Sizes and digests for
//! verification come from [`HuggingFaceTransport::list_files`] — the
//! registry's own published manifest, never a locally computed
//! reference.

use super::{ModelTransport, PullProgress};
use crate::card::VendorMeta;
use crate::error::HubError;
use crate::uri::ModelUri;
use futures_util::StreamExt;
use reqwest::header::RANGE;
use std::path::Path;
use tokio::io::AsyncWriteExt;

const HF_API: &str = "https://huggingface.co";

/// Chunk size for streaming downloads (64 KB).
const CHUNK_SIZE: usize = 64 * 1024;

/// Transport for the HuggingFace Hub.
pub struct HuggingFaceTransport {
    client: reqwest::Client,
    api_url: String,
    token: Option<String>,
}

impl Default for HuggingFaceTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HuggingFaceTransport {
    /// Create a new transport using the default HuggingFace API URL.
    pub fn new() -> Self {
        let token = std::env::var("HF_TOKEN").ok();
        Self {
            client: reqwest::Client::new(),
            api_url: HF_API.to_string(),
            token,
        }
    }

    /// Create a transport pointing at a custom API URL (for testing).
    #[cfg(test)]
    fn with_api_url(api_url: &str) -> Self {
        Self {
            client: reqwest::Client::new(),
            api_url: api_url.to_string(),
            token: None,
        }
    }

    /// Resolve which file to download from a HuggingFace repo.
    ///
    /// If the URI includes a specific file path, returns it directly.
    /// Otherwise queries the HF API and returns the first GGUF file.
    async fn resolve_filename(
        &self,
        org: &str,
        repo: &str,
        specific_file: Option<&str>,
    ) -> Result<String, HubError> {
        match specific_file {
            Some(f) => Ok(f.to_string()),
            None => {
                let api_url = format!("{}/api/models/{org}/{repo}", self.api_url);
                let mut req = self.client.get(&api_url);
                if let Some(token) = &self.token {
                    req = req.bearer_auth(token);
                }

                let resp = req
                    .send()
                    .await?
                    .error_for_status()
                    .map_err(|e| HubError::Registry(format!("HF API error: {e}")))?;

                let info: serde_json::Value = resp.json().await?;
                let siblings = info["siblings"]
                    .as_array()
                    .ok_or_else(|| HubError::Registry("no files in HF repo".to_string()))?;

                siblings
                    .iter()
                    .filter_map(|s| s["rfilename"].as_str())
                    .find(|name| name.ends_with(".gguf"))
                    .map(|s| s.to_string())
                    .ok_or_else(|| HubError::NotFound(format!("no GGUF file in {org}/{repo}")))
            }
        }
    }

    /// Parse org/repo (and optional file) from a URI path.
    fn parse_parts(uri: &ModelUri) -> Result<(&str, &str, Option<&str>), HubError> {
        let parts: Vec<&str> = uri.path.splitn(3, '/').collect();
        if parts.len() < 2 {
            return Err(HubError::InvalidUri(format!(
                "HuggingFace URI needs org/repo: {}",
                uri
            )));
        }
        Ok((parts[0], parts[1], parts.get(2).copied()))
    }

    /// List a repository's files with published sizes and digests.
    ///
    /// This is the registry's published manifest: sizes and LFS
    /// SHA-256 digests come from the HuggingFace tree API itself,
    /// never from a locally computed reference. Non-LFS files carry
    /// no digest (`sha256: None`).
    pub async fn list_files(&self, org: &str, repo: &str) -> Result<Vec<RepoFile>, HubError> {
        let mut entries = Vec::new();
        let mut url: Option<String> = Some(format!(
            "{}/api/models/{org}/{repo}/tree/main?recursive=true",
            self.api_url
        ));

        while let Some(page) = url.take() {
            let mut req = self.client.get(&page);
            if let Some(token) = &self.token {
                req = req.bearer_auth(token);
            }
            let resp = req
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Registry(format!("HF API error: {e}")))?;
            let link_next = resp
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|v| v.to_str().ok())
                .and_then(|link| {
                    link.split(',').find_map(|part| {
                        let (url_part, rel_part) = part.split_once(';')?;
                        rel_part.contains(r#"rel="next""#).then(|| {
                            url_part
                                .trim()
                                .trim_start_matches('<')
                                .trim_end_matches('>')
                        })
                    })
                })
                .map(str::to_string);
            let page_entries: serde_json::Value = resp.json().await?;
            let arr = page_entries
                .as_array()
                .ok_or_else(|| HubError::Registry("tree API returned no array".into()))?;
            for item in arr {
                if item["type"].as_str() != Some("file") {
                    continue;
                }
                let path = item["path"]
                    .as_str()
                    .ok_or_else(|| HubError::Registry("tree entry without path".into()))?;
                // LFS files carry size + oid in the `lfs` subobject;
                // plain git files carry `size` at the top level.
                let (size, sha256) = match item.get("lfs") {
                    Some(lfs) => (
                        lfs["size"].as_u64().or_else(|| item["size"].as_u64()),
                        lfs["oid"].as_str().map(str::to_string),
                    ),
                    None => (item["size"].as_u64(), None),
                };
                entries.push(RepoFile {
                    path: path.to_string(),
                    size: size.unwrap_or(0),
                    sha256,
                });
            }
            url = link_next;
        }
        Ok(entries)
    }

    /// Pull a file to `dest`, resuming from a partial file if one
    /// exists.
    ///
    /// Unlike [`ModelTransport::pull_to_file`], which creates `dest`
    /// fresh and removes it on failure, this method:
    ///
    /// - sends `Range: bytes=N-` when `dest` already holds `N` bytes,
    ///   appending the server's `206 Partial Content` response;
    /// - truncates and restarts when the server answers `200 OK`
    ///   despite the range request (it does not support ranges);
    /// - treats a body that ends before the announced length as an
    ///   error ([`HubError::Download`]) while KEEPING the partial
    ///   file, so a retry continues from where it stopped.
    ///
    /// The progress callback reports total bytes on disk
    /// (`downloaded` starts at the resumed offset).
    pub fn pull_to_file_resumable<'a>(
        &'a self,
        uri: &'a ModelUri,
        dest: &'a Path,
        on_progress: Option<&'a (dyn Fn(PullProgress) + Send + Sync)>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), HubError>> + Send + 'a>>
    {
        Box::pin(async move {
            let (org, repo, specific_file) = Self::parse_parts(uri)?;
            let filename = self.resolve_filename(org, repo, specific_file).await?;

            if let Some(parent) = dest.parent()
                && !parent.exists()
            {
                return Err(HubError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("parent directory does not exist: {}", parent.display()),
                )));
            }

            let download_url = format!("{}/{org}/{repo}/resolve/main/{filename}", self.api_url);
            let existing = match tokio::fs::metadata(dest).await {
                Ok(m) => m.len(),
                Err(_) => 0,
            };

            let mut req = self.client.get(&download_url);
            if existing > 0 {
                req = req.header(RANGE, format!("bytes={existing}-"));
            }
            if let Some(token) = &self.token {
                req = req.bearer_auth(token);
            }

            let resp = req
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Download(format!("HF download failed: {e}")))?;

            tracing::info!(
                repo = format!("{org}/{repo}"),
                file = %filename,
                resume_from = existing,
                status = %resp.status(),
                "Pulling from HuggingFace (resumable)"
            );

            let partial = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
            // A 206 that does not start at our offset would corrupt the
            // file; a 200 after a range request means the server sent
            // the whole body and we must truncate.
            let start = if partial {
                let content_range = resp
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                let range_start = content_range
                    .strip_prefix("bytes ")
                    .and_then(|s| s.split_once('-'))
                    .and_then(|(start, _)| start.trim().parse::<u64>().ok());
                match range_start {
                    Some(s) if s == existing => s,
                    _ => {
                        return Err(HubError::Download(format!(
                            "server resumed at a different offset (requested {existing}, got \
                             {content_range})"
                        )));
                    }
                }
            } else {
                0
            };

            let body_len = resp.content_length();
            let total = body_len.map(|l| l + start);

            let file = if partial {
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(dest)
                    .await?
            } else {
                tokio::fs::File::create(dest).await?
            };
            let mut writer = tokio::io::BufWriter::with_capacity(CHUNK_SIZE, file);
            let mut stream = resp.bytes_stream();
            let mut downloaded: u64 = start;

            let result: Result<(), HubError> = async {
                while let Some(chunk_result) = stream.next().await {
                    let chunk = chunk_result?;
                    writer.write_all(&chunk).await?;
                    downloaded += chunk.len() as u64;
                    if let Some(cb) = on_progress {
                        cb(PullProgress { downloaded, total });
                    }
                }
                writer.flush().await?;
                writer.shutdown().await?;
                if let Some(t) = total
                    && downloaded < t
                {
                    return Err(HubError::Download(format!(
                        "incomplete body: {downloaded} of {t} bytes"
                    )));
                }
                Ok(())
            }
            .await;

            // A partial file is deliberately KEPT so the next attempt
            // resumes from it.
            if let Err(ref e) = result {
                tracing::warn!(
                    dest = %dest.display(),
                    error = %e,
                    downloaded,
                    "Download interrupted; partial file kept for resume"
                );
            }
            result
        })
    }
}

/// A file in a HuggingFace repository, as published by the registry.
#[derive(Debug, Clone)]
pub struct RepoFile {
    /// Repo-relative path (may contain `/` for nested files).
    pub path: String,
    /// Published size in bytes.
    pub size: u64,
    /// Published SHA-256 digest (LFS files only).
    pub sha256: Option<String>,
}

impl ModelTransport for HuggingFaceTransport {
    fn pull<'a>(
        &'a self,
        uri: &'a ModelUri,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, HubError>> + Send + 'a>>
    {
        Box::pin(async move {
            // Stream to a temp file, then read back.
            // This keeps the in-memory pull() API but avoids holding
            // the entire response in reqwest's buffer.
            let tmp = tempfile::NamedTempFile::new().map_err(HubError::Io)?;
            let tmp_path = tmp.path().to_path_buf();

            self.pull_to_file(uri, &tmp_path, None).await?;

            let data = tokio::fs::read(&tmp_path).await?;
            Ok(data)
        })
    }

    fn pull_to_file<'a>(
        &'a self,
        uri: &'a ModelUri,
        dest: &'a Path,
        on_progress: Option<&'a (dyn Fn(PullProgress) + Send + Sync)>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), HubError>> + Send + 'a>>
    {
        Box::pin(async move {
            let (org, repo, specific_file) = Self::parse_parts(uri)?;
            let filename = self.resolve_filename(org, repo, specific_file).await?;

            // Ensure parent directory exists
            if let Some(parent) = dest.parent()
                && !parent.exists()
            {
                return Err(HubError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("parent directory does not exist: {}", parent.display()),
                )));
            }

            let download_url = format!("{}/{org}/{repo}/resolve/main/{filename}", self.api_url);
            tracing::info!(
                repo = format!("{org}/{repo}"),
                file = %filename,
                "Pulling from HuggingFace (streaming)"
            );

            let mut req = self.client.get(&download_url);
            if let Some(token) = &self.token {
                req = req.bearer_auth(token);
            }

            let resp = req
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Download(format!("HF download failed: {e}")))?;

            // Read Content-Length for progress reporting
            let total_size = resp.content_length();

            // Stream response body to disk in chunks
            let file = tokio::fs::File::create(dest).await?;
            let mut writer = tokio::io::BufWriter::with_capacity(CHUNK_SIZE, file);
            let mut stream = resp.bytes_stream();
            let mut downloaded: u64 = 0;

            let result: Result<(), HubError> = async {
                while let Some(chunk_result) = stream.next().await {
                    let chunk = chunk_result?;
                    writer.write_all(&chunk).await?;
                    downloaded += chunk.len() as u64;

                    if let Some(cb) = on_progress {
                        cb(PullProgress {
                            downloaded,
                            total: total_size,
                        });
                    }
                }
                writer.flush().await?;
                writer.shutdown().await?;
                Ok(())
            }
            .await;

            // Clean up partial file on error
            if let Err(ref e) = result {
                tracing::warn!(
                    dest = %dest.display(),
                    error = %e,
                    "Download failed, removing partial file"
                );
                let _ = tokio::fs::remove_file(dest).await;
            }

            result
        })
    }

    fn metadata<'a>(
        &'a self,
        uri: &'a ModelUri,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<VendorMeta, HubError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let (org, repo, _) = Self::parse_parts(uri)?;

            let api_url = format!("{}/api/models/{org}/{repo}", self.api_url);
            let mut req = self.client.get(&api_url);
            if let Some(token) = &self.token {
                req = req.bearer_auth(token);
            }

            let resp = req
                .send()
                .await?
                .error_for_status()
                .map_err(|e| HubError::Registry(format!("HF API error: {e}")))?;

            let info: serde_json::Value = resp.json().await?;

            let mut meta = VendorMeta {
                source: Some("huggingface".into()),
                ..Default::default()
            };

            // Pipeline tag -> tasks
            if let Some(tag) = info["pipeline_tag"].as_str() {
                meta.tasks = vec![tag.to_string()];
            }

            // Tags array may contain model family, quantization, etc.
            if let Some(tags) = info["tags"].as_array() {
                for tag in tags {
                    if let Some(t) = tag.as_str() {
                        if t.starts_with("license:") {
                            meta.license = Some(t.strip_prefix("license:").unwrap().to_string());
                        } else if t == "gguf" || t == "safetensors" || t == "onnx" {
                            meta.format = Some(t.to_string());
                        }
                    }
                }
            }

            // License (direct field)
            if meta.license.is_none()
                && let Some(license) = info["cardData"]["license"].as_str()
            {
                meta.license = Some(license.to_string());
            }

            // Languages
            if let Some(langs) = info["cardData"]["language"].as_array() {
                meta.languages = langs
                    .iter()
                    .filter_map(|l| l.as_str().map(|s| s.to_string()))
                    .collect();
            }

            // Model family from org/repo name
            let name_lower = repo.to_lowercase();
            for family in [
                "granite", "llama", "mistral", "qwen", "gemma", "phi", "falcon",
            ] {
                if name_lower.contains(family) {
                    meta.family = Some(family.to_string());
                    break;
                }
            }

            // Parameter count from repo name (e.g. "granite-3.3-8b-instruct-GGUF")
            for part in repo.split('-') {
                let lower = part.to_lowercase();
                if lower.ends_with('b') {
                    let num = &lower[..lower.len() - 1];
                    if num.parse::<f64>().is_ok() {
                        meta.parameters = Some(part.to_uppercase());
                        break;
                    }
                }
            }

            Ok(meta)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Helper: create a transport pointing at a wiremock server.
    fn transport_for(server: &MockServer) -> HuggingFaceTransport {
        HuggingFaceTransport::with_api_url(&server.uri())
    }

    /// Helper: build a URI for testing with a specific file.
    fn test_uri(file: &str) -> ModelUri {
        ModelUri::parse(&format!("hf://testorg/testrepo/{file}")).unwrap()
    }

    /// Helper: build a URI without a specific file (triggers GGUF lookup).
    fn test_uri_bare() -> ModelUri {
        ModelUri::parse("hf://testorg/testrepo").unwrap()
    }

    // ── Streaming download tests ──────────────────────────────────

    #[tokio::test]
    async fn pull_streams_to_file_small() {
        let server = MockServer::start().await;
        let body = vec![0xABu8; 1024]; // 1KB

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");

        transport.pull_to_file(&uri, &dest, None).await.unwrap();

        let written = tokio::fs::read(&dest).await.unwrap();
        assert_eq!(written, body);
    }

    #[tokio::test]
    async fn pull_streams_to_file_progress() {
        let server = MockServer::start().await;
        let body = vec![0x42u8; 4096];

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-length", "4096")
                    .set_body_bytes(body.clone()),
            )
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");

        let progress_log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log_clone = progress_log.clone();
        let cb = move |p: PullProgress| {
            log_clone.lock().unwrap().push(p);
        };

        transport
            .pull_to_file(&uri, &dest, Some(&cb))
            .await
            .unwrap();

        let log = progress_log.lock().unwrap();
        assert!(!log.is_empty(), "progress callback should fire");
        // Last progress entry should have downloaded == total body size
        let last = log.last().unwrap();
        assert_eq!(last.downloaded, 4096);
        assert_eq!(last.total, Some(4096));
    }

    #[tokio::test]
    async fn pull_to_nonexistent_dir_fails() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"data"))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");
        let dest = std::path::PathBuf::from("/tmp/nonexistent_navra_test_dir_xyz/model.gguf");

        let result = transport.pull_to_file(&uri, &dest, None).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, HubError::Io(_)),
            "expected Io error, got: {err}"
        );
    }

    #[tokio::test]
    async fn pull_handles_http_error() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");

        let result = transport.pull_to_file(&uri, &dest, None).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, HubError::Download(_)),
            "expected Download error, got: {err}"
        );
        // Partial file should not exist
        assert!(!dest.exists(), "partial file should be cleaned up");
    }

    #[tokio::test]
    async fn pull_handles_network_disconnect() {
        let server = MockServer::start().await;

        // Respond with a content-length header but drop the connection
        // after sending only part of the body.
        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-length", "1048576") // claim 1MB
                    .set_body_bytes(vec![0u8; 128]), // send only 128 bytes
            )
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");

        // The stream will end prematurely. The file will be written
        // but will be smaller than expected. This tests that the
        // write completes without panic. In a real scenario the
        // TCP connection would reset, producing an error. With
        // wiremock the short body is delivered cleanly, so we just
        // verify the file exists and is short.
        let result = transport.pull_to_file(&uri, &dest, None).await;
        // wiremock delivers the short body without error, so the
        // write succeeds but the file is only 128 bytes
        if result.is_ok() {
            let meta = tokio::fs::metadata(&dest).await.unwrap();
            assert_eq!(meta.len(), 128, "file should contain only partial data");
        } else {
            // If it did error (real disconnect), partial file must be cleaned up
            assert!(!dest.exists(), "partial file should be cleaned up on error");
        }
    }

    // ── Metadata tests ────────────────────────────────────────────

    fn hf_model_info_json(overrides: serde_json::Value) -> serde_json::Value {
        let mut base = serde_json::json!({
            "modelId": "testorg/testrepo",
            "tags": [],
            "siblings": [{"rfilename": "model.gguf"}],
        });
        if let serde_json::Value::Object(map) = overrides {
            for (k, v) in map {
                base[k] = v;
            }
        }
        base
    }

    #[tokio::test]
    async fn metadata_parses_pipeline_tag() {
        let server = MockServer::start().await;

        let info = hf_model_info_json(serde_json::json!({
            "pipeline_tag": "text-generation"
        }));

        Mock::given(method("GET"))
            .and(path("/api/models/testorg/testrepo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&info))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri_bare();
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.tasks, vec!["text-generation"]);
        assert_eq!(meta.source, Some("huggingface".into()));
    }

    #[tokio::test]
    async fn metadata_parses_license_from_tags() {
        let server = MockServer::start().await;

        let info = hf_model_info_json(serde_json::json!({
            "tags": ["gguf", "license:apache-2.0"]
        }));

        Mock::given(method("GET"))
            .and(path("/api/models/testorg/testrepo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&info))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri_bare();
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.license, Some("apache-2.0".into()));
        assert_eq!(meta.format, Some("gguf".into()));
    }

    #[tokio::test]
    async fn metadata_parses_license_from_card_data() {
        let server = MockServer::start().await;

        // No license: tag, but cardData.license is set
        let info = hf_model_info_json(serde_json::json!({
            "tags": ["gguf"],
            "cardData": {
                "license": "mit"
            }
        }));

        Mock::given(method("GET"))
            .and(path("/api/models/testorg/testrepo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&info))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri_bare();
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.license, Some("mit".into()));
    }

    #[tokio::test]
    async fn metadata_detects_model_family() {
        let server = MockServer::start().await;

        let info = hf_model_info_json(serde_json::json!({}));

        Mock::given(method("GET"))
            .and(path("/api/models/ibm-granite/granite-3.3-8b"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&info))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = ModelUri::parse("hf://ibm-granite/granite-3.3-8b").unwrap();
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.family, Some("granite".into()));
    }

    #[tokio::test]
    async fn metadata_extracts_parameter_count() {
        let server = MockServer::start().await;

        let info = hf_model_info_json(serde_json::json!({}));

        Mock::given(method("GET"))
            .and(path("/api/models/ibm-granite/granite-3.3-8b"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&info))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = ModelUri::parse("hf://ibm-granite/granite-3.3-8b").unwrap();
        let meta = transport.metadata(&uri).await.unwrap();

        assert_eq!(meta.parameters, Some("8B".into()));
    }

    // ── Resumable download tests ─────────────────────────────────

    fn partial_8k() -> Vec<u8> {
        (0..8192u32).map(|i| (i % 251) as u8).collect()
    }

    #[tokio::test]
    async fn resumable_appends_from_partial() {
        let server = MockServer::start().await;
        let body = partial_8k();
        let (prefix, tail) = body.split_at(4096);

        // Pre-existing partial: the first 4096 bytes.
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");
        tokio::fs::write(&dest, prefix).await.unwrap();

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .and(header("range", "bytes=4096-"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 4096-8191/8192")
                    .insert_header("content-length", "4096")
                    .set_body_bytes(tail.to_vec()),
            )
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");

        transport
            .pull_to_file_resumable(&uri, &dest, None)
            .await
            .unwrap();

        let written = tokio::fs::read(&dest).await.unwrap();
        assert_eq!(written, body);
    }

    #[tokio::test]
    async fn resumable_restarts_when_server_ignores_range() {
        let server = MockServer::start().await;
        let body = partial_8k();

        // Pre-existing partial of 4096 bytes; the server answers 200
        // with the whole body (no range support).
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");
        tokio::fs::write(&dest, vec![0xFFu8; 4096]).await.unwrap();

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");

        transport
            .pull_to_file_resumable(&uri, &dest, None)
            .await
            .unwrap();

        let written = tokio::fs::read(&dest).await.unwrap();
        assert_eq!(written, body, "200 must truncate and rewrite from zero");
    }

    #[tokio::test]
    async fn resumable_from_scratch_writes_full_body() {
        let server = MockServer::start().await;
        let body = partial_8k();

        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");

        transport
            .pull_to_file_resumable(&uri, &dest, None)
            .await
            .unwrap();

        let written = tokio::fs::read(&dest).await.unwrap();
        assert_eq!(written, body);
    }

    #[tokio::test]
    async fn resumable_keeps_partial_on_incomplete_body() {
        let server = MockServer::start().await;
        let body = partial_8k();
        let (prefix, tail) = body.split_at(4096);
        let short: Vec<u8> = tail[..128].to_vec();

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");
        tokio::fs::write(&dest, prefix).await.unwrap();

        // Claims 4096 bytes but delivers only 128: the stream ends
        // early. Whether wiremock surfaces this as an error or a
        // clean short body, the partial file must survive for resume.
        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .and(header("range", "bytes=4096-"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 4096-8191/8192")
                    .insert_header("content-length", "4096")
                    .set_body_bytes(short.clone()),
            )
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");

        let _ = transport.pull_to_file_resumable(&uri, &dest, None).await;

        let written = tokio::fs::read(&dest).await.unwrap();
        assert!(
            !written.is_empty() && written.len() <= prefix.len() + short.len(),
            "partial kept within the received range, got {} bytes",
            written.len()
        );
        assert_eq!(&written[..prefix.len()], prefix);
        assert!(dest.exists(), "partial file must be kept for resume");
    }

    #[tokio::test]
    async fn resumable_errors_on_wrong_resume_offset() {
        let server = MockServer::start().await;
        let body = partial_8k();

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");
        tokio::fs::write(&dest, &body[..4096]).await.unwrap();

        // Server resumes at 0 instead of the requested 4096: appending
        // would corrupt the file, so this must be an error and the
        // file must be left untouched.
        Mock::given(method("GET"))
            .and(path("/testorg/testrepo/resolve/main/model.gguf"))
            .and(header("range", "bytes=4096-"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 0-8191/8192")
                    .set_body_bytes(body.clone()),
            )
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let uri = test_uri("model.gguf");

        let result = transport.pull_to_file_resumable(&uri, &dest, None).await;
        assert!(result.is_err(), "wrong resume offset must fail");

        let written = tokio::fs::read(&dest).await.unwrap();
        assert_eq!(written.len(), 4096, "existing partial left untouched");
    }

    // ── Tree-manifest tests ──────────────────────────────────────

    #[tokio::test]
    async fn list_files_parses_tree_api() {
        let server = MockServer::start().await;

        let tree = serde_json::json!([
            {
                "type": "file",
                "path": "consolidated-00001-of-00013.safetensors",
                "size": 19994874132u64,
                "oid": "irrelevant-git-oid",
                "lfs": {
                    "oid": "fa8c9c0a6b449f62ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff",
                    "size": 19994874132u64,
                    "pointerSize": 133
                }
            },
            {
                "type": "file",
                "path": "params.json",
                "size": 3619,
                "oid": "another-git-oid"
            },
            {
                "type": "directory",
                "path": "subdir",
                "size": 0
            }
        ]);

        Mock::given(method("GET"))
            .and(path("/api/models/testorg/testrepo/tree/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&tree))
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let files = transport.list_files("testorg", "testrepo").await.unwrap();

        assert_eq!(files.len(), 2, "directories are skipped");
        assert_eq!(files[0].path, "consolidated-00001-of-00013.safetensors");
        assert_eq!(files[0].size, 19994874132);
        assert_eq!(
            files[0].sha256.as_deref(),
            Some("fa8c9c0a6b449f62ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff")
        );
        assert_eq!(files[1].path, "params.json");
        assert_eq!(files[1].size, 3619);
        assert_eq!(files[1].sha256, None, "non-LFS files carry no digest");
    }

    #[tokio::test]
    async fn list_files_follows_pagination() {
        let server = MockServer::start().await;

        let page1 = serde_json::json!([
            {"type": "file", "path": "a.bin", "size": 1, "lfs": {"oid": "a".repeat(64), "size": 1}}
        ]);
        let page2 = serde_json::json!([
            {"type": "file", "path": "b.bin", "size": 2, "lfs": {"oid": "b".repeat(64), "size": 2}}
        ]);

        // Page 1 carries the Link header pointing at page 2.
        Mock::given(method("GET"))
            .and(path("/api/models/testorg/testrepo/tree/main"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(
                        "link",
                        format!(
                            "<{}/api/models/testorg/testrepo/tree/page2>; rel=\"next\"",
                            server.uri()
                        ),
                    )
                    .set_body_json(&page1),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/models/testorg/testrepo/tree/page2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&page2))
            .expect(1)
            .mount(&server)
            .await;

        let transport = transport_for(&server);
        let files = transport.list_files("testorg", "testrepo").await.unwrap();

        assert_eq!(files.len(), 2, "both pages collected");
        assert_eq!(files[0].path, "a.bin");
        assert_eq!(files[1].path, "b.bin");
    }
}
