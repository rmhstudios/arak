//! Checksummed downloads that resume and use several connections.
//!
//! A file is fetched in 8 MiB segments by a handful of workers writing
//! straight to their offsets. Finished segments are recorded beside the
//! partial file, so an interrupted 400 MB engine picks up where it stopped.
//! Nothing is handed to the caller before its SHA-256 matches.

use std::collections::BTreeSet;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, bail};
use futures_util::{StreamExt as _, stream};
use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::paths::{read_json, write_json};
use crate::task::Task;

const SEGMENT: u64 = 8 * 1024 * 1024;
const CONNECTIONS: usize = 8;
const ATTEMPTS: u32 = 5;
/// Offsets and checksums are of the file itself, not a compressed form of it.
const IDENTITY: &str = "identity";

/// The HTTP client everything shares: pooled, HTTP/2, rustls.
pub fn http_client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(format!("Arak/{}", crate::update::VERSION))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(CONNECTIONS)
        .build()?)
}

#[derive(Serialize, Deserialize, Default)]
struct Resume {
    url: String,
    total: u64,
    done: BTreeSet<u64>,
}

/// Downloads `url` to `dest`. With a `sha256` an existing matching file is
/// kept, and a mismatch is an error; without one the file is always fetched.
pub async fn fetch(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    sha256: Option<&str>,
    task: &Task,
) -> anyhow::Result<()> {
    if let Some(sha) = sha256
        && dest.is_file()
        && file_sha256(dest).await? == sha.to_lowercase()
    {
        return Ok(());
    }
    if let Some(local) = url.strip_prefix("file://") {
        tokio::fs::copy(local, dest).await?;
    } else {
        anyhow::ensure!(
            url.starts_with("https://"),
            "refusing a download without HTTPS: {url}"
        );
        download(http, url, dest, task)
            .await
            .with_context(|| format!("downloading {url}"))?;
    }
    if let Some(sha) = sha256 {
        let actual = file_sha256(dest).await?;
        if actual != sha.to_lowercase() {
            let _ = tokio::fs::remove_file(dest).await;
            bail!("checksum mismatch for {url}: expected {sha}, got {actual}");
        }
    }
    Ok(())
}

async fn download(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    task: &Task,
) -> anyhow::Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let part = with_suffix(dest, ".part");
    let record = with_suffix(dest, ".part.json");

    // One byte tells us the length and whether the server does ranges.
    let probe = http
        .get(url)
        .header(header::ACCEPT_ENCODING, IDENTITY)
        .header(header::RANGE, "bytes=0-0")
        .send()
        .await?
        .error_for_status()?;
    let total = (probe.status() == StatusCode::PARTIAL_CONTENT)
        .then(|| {
            let range = probe.headers().get(header::CONTENT_RANGE)?.to_str().ok()?;
            range.rsplit('/').next()?.parse::<u64>().ok()
        })
        .flatten()
        .filter(|t| *t > 0);
    // Later requests skip the redirect (GitHub signs a storage URL).
    let resolved = probe.url().to_string();
    let Some(total) = total else {
        return whole(http, url, dest, &part, task).await;
    };
    drop(probe);

    let mut resume: Resume = read_json(&record).unwrap_or_default();
    if resume.url != url || resume.total != total || !part.is_file() {
        resume = Resume {
            url: url.to_owned(),
            total,
            done: BTreeSet::new(),
        };
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)?;
    file.set_len(total)?;
    let file = Arc::new(file);

    let segments: Vec<u64> = (0..total.div_ceil(SEGMENT))
        .filter(|i| !resume.done.contains(i))
        .collect();
    task.set_total(total);
    task.set_done(
        resume
            .done
            .iter()
            .map(|i| segment_len(*i, total))
            .sum::<u64>(),
    );
    let resume = Arc::new(Mutex::new(resume));

    let mut work = stream::iter(segments.into_iter().map(|index| {
        let (file, resolved) = (file.clone(), resolved.clone());
        async move {
            segment(http, url, &resolved, index, total, &file, task).await?;
            anyhow::Ok(index)
        }
    }))
    .buffer_unordered(CONNECTIONS);
    while let Some(result) = work.next().await {
        let index = result?;
        let mut resume = resume.lock().expect("resume lock");
        resume.done.insert(index);
        write_json(&record, &*resume)?;
    }
    drop(work);
    tokio::task::spawn_blocking(move || file.sync_all()).await??;
    tokio::fs::rename(&part, dest).await?;
    let _ = tokio::fs::remove_file(&record).await;
    Ok(())
}

fn segment_len(index: u64, total: u64) -> u64 {
    SEGMENT.min(total - index * SEGMENT)
}

async fn segment(
    http: &reqwest::Client,
    url: &str,
    resolved: &str,
    index: u64,
    total: u64,
    file: &Arc<std::fs::File>,
    task: &Task,
) -> anyhow::Result<()> {
    let start = index * SEGMENT;
    let len = segment_len(index, total);
    let mut written = 0u64;
    let mut last = anyhow::anyhow!("no attempt made");
    for attempt in 0..ATTEMPTS {
        task.check()?;
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(400 << attempt)).await;
        }
        // A signed URL can expire on a slow line: go back to the original.
        let target = if attempt == 0 { resolved } else { url };
        let result: anyhow::Result<()> = async {
            let response = http
                .get(target)
                .header(header::ACCEPT_ENCODING, IDENTITY)
                .header(
                    header::RANGE,
                    format!("bytes={}-{}", start + written, start + len - 1),
                )
                .send()
                .await?
                .error_for_status()?;
            anyhow::ensure!(
                response.status() == StatusCode::PARTIAL_CONTENT,
                "server ignored the range request"
            );
            let mut body = response.bytes_stream();
            loop {
                let chunk = tokio::select! {
                    _ = task.token().cancelled() => bail!(crate::task::Cancelled),
                    chunk = body.next() => chunk,
                };
                let Some(chunk) = chunk else { break };
                let chunk = chunk?;
                anyhow::ensure!(
                    written + chunk.len() as u64 <= len,
                    "server sent too much data"
                );
                // The page cache absorbs these writes; they do not block.
                file.write_all_at(&chunk, start + written)?;
                written += chunk.len() as u64;
                task.advance(chunk.len() as u64);
            }
            anyhow::ensure!(written == len, "connection closed early");
            Ok(())
        }
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    task.check()?;
    Err(last)
}

/// For servers without range support: one connection, no resume.
async fn whole(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    part: &Path,
    task: &Task,
) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let response = http
        .get(url)
        .header(header::ACCEPT_ENCODING, IDENTITY)
        .send()
        .await?
        .error_for_status()?;
    task.set_total(response.content_length().unwrap_or(0));
    let mut file = tokio::fs::File::create(part).await?;
    let mut body = response.bytes_stream();
    loop {
        let chunk = tokio::select! {
            _ = task.token().cancelled() => bail!(crate::task::Cancelled),
            chunk = body.next() => chunk,
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk?;
        file.write_all(&chunk).await?;
        task.advance(chunk.len() as u64);
    }
    file.sync_all().await?;
    drop(file);
    tokio::fs::rename(part, dest).await?;
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// SHA-256 of a file as lowercase hex (uses the CPU's crypto extensions).
pub async fn file_sha256(path: &Path) -> anyhow::Result<String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let mut file = std::fs::File::open(&path)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        anyhow::Ok(hex::encode(hash.finalize()))
    })
    .await?
}
