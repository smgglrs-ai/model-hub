//! `hubpull` — the model-hub staging CLI.
//!
//! Pulls single model files from the HuggingFace Hub to a chosen
//! directory (never a tempfs), resuming partial downloads, and
//! verifies the result against the registry's own published
//! manifest (sizes + LFS SHA-256 digests) — the external ground
//! truth, never a locally computed reference.
//!
//! Big-model exercises (the first: the NemoChonk-Flash 422B staging
//! for smgglrs-ai/tempura#53) need exactly the pieces the cache
//! path cannot provide: direct-to-destination streaming with a
//! resume, a disk-space floor, and fail-closed verification.
//!
//! Usage:
//!
//! ```text
//! hubpull manifest <hf://org/repo>
//!     Print the registry's published manifest (path, size, sha256).
//!
//! hubpull pull <hf://org/repo/file> [--out DIR] [--min-free-gb N]
//!              [--retries N]
//!     Ensure the file exists at DIR/<basename> and matches the
//!     published size + digest. Downloads resumably; a failed
//!     attempt keeps the partial and the next attempt continues
//!     from it. Already-verified files are skipped. Aborts (exit 6)
//!     when DIR's filesystem drops below the --min-free-gb floor.
//!
//! hubpull verify <hf://org/repo/file> --dir DIR
//!     Verify one staged file against the manifest without
//!     downloading anything.
//! ```
//!
//! Exit codes: 0 success · 2 usage error · 3 file missing ·
//! 4 size mismatch · 5 digest mismatch · 6 disk floor · 7 retries
//! exhausted.

use model_hub::HuggingFaceTransport;
use model_hub::{ModelUri, PullProgress};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const DEFAULT_MIN_FREE_GB: u64 = 50;
const DEFAULT_RETRIES: u32 = 20;
const RETRY_PAUSE: Duration = Duration::from_secs(5);
/// Log a progress line after this many new bytes, or this much time.
const PROGRESS_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_secs(60);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("hubpull: {err}");
            2
        }
    };
    std::process::exit(code);
}

fn usage() -> String {
    "usage:
  hubpull manifest <hf://org/repo>
  hubpull pull <hf://org/repo/file> [--out DIR] [--min-free-gb N] [--retries N]
  hubpull verify <hf://org/repo/file> --dir DIR"
        .to_string()
}

fn run(args: Vec<String>) -> Result<i32, String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    match args.first().map(String::as_str) {
        Some("manifest") if args.len() == 2 => runtime.block_on(cmd_manifest(&args[1])).map(|_| 0),
        Some("pull") if args.len() >= 2 => {
            let (out, min_free_gb, retries) = parse_pull_args(&args[2..])?;
            runtime.block_on(cmd_pull(&args[1], &out, min_free_gb, retries))
        }
        Some("verify") if args.len() >= 2 => {
            let dir = parse_verify_args(&args[2..])?;
            runtime.block_on(cmd_verify(&args[1], &dir))
        }
        _ => Err(usage()),
    }
}

fn parse_pull_args(flags: &[String]) -> Result<(PathBuf, u64, u32), String> {
    let mut out = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut min_free_gb = DEFAULT_MIN_FREE_GB;
    let mut retries = DEFAULT_RETRIES;
    let mut i = 0;
    while i < flags.len() {
        match flags[i].as_str() {
            "--out" => {
                i += 1;
                out = PathBuf::from(flags.get(i).ok_or("--out needs a value")?.as_str());
            }
            "--min-free-gb" => {
                i += 1;
                min_free_gb = flags
                    .get(i)
                    .ok_or("--min-free-gb needs a value")?
                    .parse()
                    .map_err(|_| "--min-free-gb needs a number")?;
            }
            "--retries" => {
                i += 1;
                retries = flags
                    .get(i)
                    .ok_or("--retries needs a value")?
                    .parse()
                    .map_err(|_| "--retries needs a number")?;
            }
            other => return Err(format!("unknown flag: {other}")),
        }
        i += 1;
    }
    Ok((out, min_free_gb, retries))
}

fn parse_verify_args(flags: &[String]) -> Result<PathBuf, String> {
    let mut dir = None;
    let mut i = 0;
    while i < flags.len() {
        match flags[i].as_str() {
            "--dir" => {
                i += 1;
                dir = Some(PathBuf::from(
                    flags.get(i).ok_or("--dir needs a value")?.as_str(),
                ));
            }
            other => return Err(format!("unknown flag: {other}")),
        }
        i += 1;
    }
    dir.ok_or_else(|| "verify needs --dir".to_string())
}

/// Split an HF URI path into (org, repo, file-path); the file-path
/// part is mandatory for pull/verify.
fn split_file_uri(uri: &ModelUri) -> Result<(String, String, String), String> {
    let parts: Vec<&str> = uri.path.splitn(3, '/').collect();
    if parts.len() < 3 || parts[2].is_empty() {
        return Err(format!("expected hf://org/repo/file, got {}", uri));
    }
    Ok((
        parts[0].to_string(),
        parts[1].to_string(),
        parts[2].to_string(),
    ))
}

fn transport() -> HuggingFaceTransport {
    HuggingFaceTransport::new()
}

fn base_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
}

async fn cmd_manifest(uri_str: &str) -> Result<(), String> {
    let uri = ModelUri::parse(uri_str).map_err(|e| e.to_string())?;
    let parts: Vec<&str> = uri.path.splitn(3, '/').collect();
    if parts.len() < 2 {
        return Err(format!("expected hf://org/repo, got {uri}"));
    }
    let files = transport()
        .list_files(parts[0], parts[1])
        .await
        .map_err(|e| e.to_string())?;
    let mut total: u64 = 0;
    for f in &files {
        total += f.size;
        println!(
            "{}\t{}\t{}",
            f.path,
            f.size,
            f.sha256.as_deref().unwrap_or("-")
        );
    }
    println!("TOTAL\t{total}\t{} files", files.len());
    Ok(())
}

/// Streaming SHA-256 of a file on disk.
fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut reader = std::io::BufReader::with_capacity(8 * 1024 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 8 * 1024 * 1024];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Size + digest check of a staged file against the manifest entry.
/// Returns Ok(()) or the exit code for the failure class.
fn check_file(dest: &Path, entry_size: u64, entry_sha256: Option<&str>) -> Result<i32, String> {
    let meta = match std::fs::metadata(dest) {
        Ok(m) => m,
        Err(_) => return Ok(3),
    };
    if meta.len() != entry_size {
        eprintln!(
            "size mismatch for {}: staged {} B, manifest {} B",
            dest.display(),
            meta.len(),
            entry_size
        );
        return Ok(4);
    }
    match entry_sha256 {
        Some(expected) => {
            let actual = sha256_file_hex(dest)?;
            if actual != expected {
                eprintln!(
                    "digest mismatch for {}: expected {expected}, got {actual}",
                    dest.display()
                );
                return Ok(5);
            }
        }
        None => {
            eprintln!(
                "warning: {} has no published digest (non-LFS); size checked only",
                dest.display()
            );
        }
    }
    Ok(0)
}

async fn cmd_pull(
    uri_str: &str,
    out: &Path,
    min_free_gb: u64,
    retries: u32,
) -> Result<i32, String> {
    let uri = ModelUri::parse(uri_str).map_err(|e| e.to_string())?;
    let (org, repo, file) = split_file_uri(&uri)?;

    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;

    let manifest = transport()
        .list_files(&org, &repo)
        .await
        .map_err(|e| e.to_string())?;
    let entry = manifest
        .iter()
        .find(|f| f.path == file)
        .ok_or_else(|| format!("{file} not in {org}/{repo} manifest"))?;

    let dest = out.join(base_name(&file));
    println!(
        "target: {org}/{repo}/{file} -> {} ({} B)",
        dest.display(),
        entry.size
    );

    // Pre-existing state: a COMPLETE file is digest-checked and
    // skipped; a SMALLER file is an interrupted download's partial
    // and is resumed, never discarded; anything larger is corrupt.
    match std::fs::metadata(&dest) {
        Err(_) => println!("no staged file yet: downloading"),
        Ok(meta) if meta.len() == entry.size => {
            match check_file(&dest, entry.size, entry.sha256.as_deref()) {
                Ok(0) => {
                    println!("already staged and verified: {}", dest.display());
                    return Ok(0);
                }
                Ok(_) => {
                    eprintln!("complete file fails verification; removing and re-pulling");
                    std::fs::remove_file(&dest).map_err(|e| e.to_string())?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(meta) if meta.len() > entry.size => {
            eprintln!(
                "staged file larger than manifest ({} > {}); removing and re-pulling",
                meta.len(),
                entry.size
            );
            std::fs::remove_file(&dest).map_err(|e| e.to_string())?;
        }
        Ok(meta) => println!(
            "partial staged file ({} of {} B): resuming",
            meta.len(),
            entry.size
        ),
    }

    let floor = min_free_gb * 1024 * 1024 * 1024;
    let progress = Mutex::new((0u64, Instant::now()));

    for attempt in 1..=retries {
        let free = fs4::available_space(out).map_err(|e| e.to_string())?;
        if free < floor {
            eprintln!(
                "disk floor: {} free < {min_free_gb} GiB floor at {}",
                free,
                out.display()
            );
            return Ok(6);
        }

        let cb = |p: PullProgress| {
            let mut state = progress.lock().unwrap();
            let (last_bytes, last_time) = *state;
            let now = Instant::now();
            if p.downloaded.saturating_sub(last_bytes) >= PROGRESS_BYTES
                || now.duration_since(last_time) >= PROGRESS_EVERY
            {
                match p.total {
                    Some(t) => println!(
                        "progress: {}/{} B ({:.1}%)",
                        p.downloaded,
                        t,
                        100.0 * p.downloaded as f64 / t as f64
                    ),
                    None => println!("progress: {}/? B", p.downloaded),
                }
                *state = (p.downloaded, now);
            }
        };

        println!("attempt {attempt}/{retries}: pulling (resumable)");
        match transport()
            .pull_to_file_resumable(&uri, &dest, Some(&cb))
            .await
        {
            Ok(()) => match check_file(&dest, entry.size, entry.sha256.as_deref()) {
                Ok(0) => {
                    println!("staged and verified: {}", dest.display());
                    return Ok(0);
                }
                Ok(code) => {
                    eprintln!("verification failed (code {code}); removing and retrying");
                    std::fs::remove_file(&dest).map_err(|e| e.to_string())?;
                }
                Err(e) => return Err(e),
            },
            Err(e) => {
                eprintln!("attempt {attempt} failed: {e}");
                std::thread::sleep(RETRY_PAUSE);
            }
        }
    }
    Ok(7)
}

async fn cmd_verify(uri_str: &str, dir: &Path) -> Result<i32, String> {
    let uri = ModelUri::parse(uri_str).map_err(|e| e.to_string())?;
    let (org, repo, file) = split_file_uri(&uri)?;
    let manifest = transport()
        .list_files(&org, &repo)
        .await
        .map_err(|e| e.to_string())?;
    let entry = manifest
        .iter()
        .find(|f| f.path == file)
        .ok_or_else(|| format!("{file} not in {org}/{repo} manifest"))?;

    let dest = dir.join(base_name(&file));
    match check_file(&dest, entry.size, entry.sha256.as_deref()) {
        Ok(0) => {
            println!("verified: {} == {org}/{repo}/{file}", dest.display());
            Ok(0)
        }
        Ok(code) => Ok(code),
        Err(e) => Err(e),
    }
}
