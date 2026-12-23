//! Installing, updating and repairing Epic builds.
//!
//! A build is a list of files cut from chunks of about a megabyte. Each chunk
//! is fetched once, checked, and written to every place it belongs. Files
//! are built under a temporary name and renamed when whole, so stopping at
//! any point leaves nothing half-written under a real name, and starting
//! again picks up from what is there.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use anyhow::Context as _;
use futures_util::{StreamExt as _, TryStreamExt as _};
use sha1::Digest as _;

use super::manifest::{File, Guid, Manifest, Part, decode_chunk};
use crate::paths::join_windows;
use crate::task::Task;

const PARALLEL: usize = 24;
const PART: &str = "arakpart";

/// One place a chunk's bytes go.
#[derive(Clone, Copy)]
struct Target {
    file: usize,
    at: u64,
    part: Part,
}

struct Job {
    manifest: Manifest,
    dest: PathBuf,
    /// Parts each file still waits for.
    waiting: Vec<AtomicU32>,
}

fn part_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(PART);
    path.with_file_name(name)
}

fn sha1_of(path: &Path) -> std::io::Result<[u8; 20]> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hash = sha1::Sha1::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buffer[..n]);
    }
}

fn is_intact(path: &Path, file: &File) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == file.size())
        && sha1_of(path).is_ok_and(|h| h == file.sha1)
}

/// Runs `f` over `items` on all cores, keeping order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut out: Vec<(usize, R)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(i) else {
                            return mine;
                        };
                        mine.push((i, f(item)));
                    }
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().expect("worker does not panic"))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, r)| r).collect()
}

/// Brings `dest` to the build `manifest` describes.
///
/// With `old`, files both builds share are trusted unless `verify` is set,
/// and pieces that only moved are copied from disk instead of downloaded.
pub async fn install(
    http: &reqwest::Client,
    servers: &[String],
    manifest: Manifest,
    old: Option<Manifest>,
    dest: &Path,
    verify: bool,
    task: &Task,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(dest)?;
    let (job, needed, moves) = {
        let (dest, task) = (dest.to_owned(), task.clone());
        tokio::task::spawn_blocking(move || prepare(manifest, old.as_ref(), dest, verify, &task))
            .await??
    };
    task.check()?;

    let total: u64 = needed
        .keys()
        .map(|g| job.manifest.chunks[g].download_size)
        .sum();
    task.set_phase("Downloading");
    task.set_total(total.max(1));
    if let Some(free) = crate::system::free_space(dest) {
        let writes: u64 = needed
            .values()
            .flatten()
            .map(|t| u64::from(t.part.size))
            .sum();
        anyhow::ensure!(
            free > writes,
            "not enough space: {} needed, {} free",
            crate::task::human_bytes(writes),
            crate::task::human_bytes(free)
        );
    }

    let job = Arc::new(job);
    let turn = Arc::new(AtomicUsize::new(0));
    // Neighbouring files' chunks stay together, which keeps disk writes local.
    let mut order: Vec<_> = needed.into_iter().collect();
    order.sort_by_key(|(_, targets)| (targets[0].file, targets[0].at));
    let work = futures_util::stream::iter(order.into_iter().map(|(guid, targets)| {
        let (job, turn) = (job.clone(), turn.clone());
        async move {
            let data = fetch_chunk(http, servers, &job.manifest, &guid, &turn, task).await?;
            let size = job.manifest.chunks[&guid].download_size;
            tokio::task::spawn_blocking(move || job.write(&guid, &data, &targets)).await??;
            task.advance(size);
            anyhow::Ok(())
        }
    }))
    .buffer_unordered(PARALLEL)
    .try_for_each(|()| async { Ok(()) });
    tokio::select! {
        result = work => result?,
        () = task.token().cancelled() => anyhow::bail!(crate::task::Cancelled),
    }

    task.set_phase("Finishing");
    let dest = dest.to_owned();
    tokio::task::spawn_blocking(move || finish(&job, &dest, moves)).await?
}

/// What was in the old build and is gone from the new one.
struct Moves {
    obsolete: Vec<PathBuf>,
}

type Needed = HashMap<Guid, Vec<Target>>;

fn prepare(
    manifest: Manifest,
    old: Option<&Manifest>,
    dest: PathBuf,
    verify: bool,
    task: &Task,
) -> anyhow::Result<(Job, Needed, Moves)> {
    task.set_phase("Checking files");
    task.set_total(manifest.install_size().max(1));
    let paths: Vec<PathBuf> = manifest
        .files
        .iter()
        .map(|f| join_windows(&dest, &f.name))
        .collect::<anyhow::Result<_>>()
        .context("the manifest names a file outside the game's folder")?;
    let known: HashMap<&str, &File> = old
        .into_iter()
        .flat_map(|m| &m.files)
        .map(|f| (f.name.as_str(), f))
        .collect();

    // Which files are already right?
    let indices: Vec<usize> = (0..paths.len()).collect();
    let complete = parallel(&indices, |&i| {
        if task.is_cancelled() {
            return false;
        }
        let (file, path) = (&manifest.files[i], &paths[i]);
        let same = known
            .get(file.name.as_str())
            .is_some_and(|o| o.sha1 == file.sha1);
        let good = if same && !verify {
            std::fs::metadata(path).is_ok_and(|m| m.len() == file.size())
        } else {
            is_intact(path, file)
        };
        // Whole, but the last run stopped before renaming it.
        let good = good
            || (is_intact(&part_path(path), file)
                && std::fs::rename(part_path(path), path).is_ok());
        task.advance(file.size());
        good
    });
    task.check()?;

    // Pieces of the old build still on disk, by what they contain.
    let mut on_disk: HashMap<Part, (PathBuf, u64)> = HashMap::new();
    for f in old.into_iter().flat_map(|m| &m.files) {
        let Ok(path) = join_windows(&dest, &f.name) else {
            continue;
        };
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == f.size()) {
            let mut at = 0;
            for part in &f.parts {
                on_disk.entry(*part).or_insert_with(|| (path.clone(), at));
                at += u64::from(part.size);
            }
        }
    }

    let mut needed = Needed::new();
    let mut waiting = Vec::with_capacity(paths.len());
    for (i, file) in manifest.files.iter().enumerate() {
        let mut left = 0;
        if !complete[i] {
            task.check()?;
            let part_file = part_path(&paths[i]);
            if let Some(parent) = part_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&part_file)?;
            out.set_len(file.size())?;
            let mut at = 0;
            for part in &file.parts {
                // Copied bytes are checked with the whole file at the end.
                let copied = !verify
                    && on_disk.get(part).is_some_and(|(source, from)| {
                        let mut data = vec![0; part.size as usize];
                        std::fs::File::open(source)
                            .and_then(|f| f.read_exact_at(&mut data, *from))
                            .and_then(|()| out.write_all_at(&data, at))
                            .is_ok()
                    });
                if !copied {
                    needed.entry(part.chunk).or_default().push(Target {
                        file: i,
                        at,
                        part: *part,
                    });
                    left += 1;
                }
                at += u64::from(part.size);
            }
        }
        waiting.push(AtomicU32::new(left));
    }

    let current: HashSet<String> = manifest
        .files
        .iter()
        .map(|f| f.name.to_lowercase())
        .collect();
    let obsolete = old
        .into_iter()
        .flat_map(|m| &m.files)
        .filter(|f| !current.contains(&f.name.to_lowercase()))
        .filter_map(|f| join_windows(&dest, &f.name).ok())
        .collect();
    Ok((
        Job {
            manifest,
            dest,
            waiting,
        },
        needed,
        Moves { obsolete },
    ))
}

impl Job {
    fn write(&self, guid: &Guid, data: &[u8], targets: &[Target]) -> anyhow::Result<()> {
        for t in targets {
            let file = &self.manifest.files[t.file];
            let start = t.part.offset as usize;
            let slice = data
                .get(start..start + t.part.size as usize)
                .with_context(|| format!("chunk {guid:x?} is too short"))?;
            let path = join_windows(&self.dest, &file.name)?;
            std::fs::OpenOptions::new()
                .write(true)
                .open(part_path(&path))?
                .write_all_at(slice, t.at)
                .with_context(|| format!("writing {}", file.name))?;
            self.waiting[t.file].fetch_sub(1, Ordering::AcqRel);
        }
        Ok(())
    }
}

/// Checks and renames the finished files and drops obsolete ones. Renames
/// wait for the end because an update copies from the files they replace.
fn finish(job: &Job, dest: &Path, moves: Moves) -> anyhow::Result<()> {
    let results = parallel(&job.manifest.files, |file| -> anyhow::Result<()> {
        let path = join_windows(dest, &file.name)?;
        let part = part_path(&path);
        if !part.exists() {
            return Ok(());
        }
        if !is_intact(&part, file) {
            let _ = std::fs::remove_file(&part);
            anyhow::bail!("{} failed its checksum. Try again", file.name);
        }
        std::fs::rename(part, path)?;
        Ok(())
    });
    debug_assert!(job.waiting.iter().all(|w| w.load(Ordering::Acquire) == 0));
    results.into_iter().collect::<anyhow::Result<()>>()?;
    remove_paths(dest, moves.obsolete);
    Ok(())
}

/// Deletes files of a build by the names its manifest gives them.
pub fn remove_files<'a>(dest: &Path, names: impl Iterator<Item = &'a str>) {
    remove_paths(dest, names.filter_map(|name| join_windows(dest, name).ok()));
}

fn remove_paths(dest: &Path, paths: impl IntoIterator<Item = PathBuf>) {
    for path in paths {
        let _ = std::fs::remove_file(&path);
        // Take folders it leaves empty along, up to the game's own.
        let mut parent = path.parent();
        while let Some(dir) = parent.filter(|d| *d != dest && d.starts_with(dest)) {
            if std::fs::remove_dir(dir).is_err() {
                break;
            }
            parent = dir.parent();
        }
    }
}

async fn fetch_chunk(
    http: &reqwest::Client,
    servers: &[String],
    manifest: &Manifest,
    guid: &Guid,
    turn: &AtomicUsize,
    task: &Task,
) -> anyhow::Result<Vec<u8>> {
    let path = manifest.chunk_path(guid).context("unknown chunk")?;
    let expected = manifest.chunks[guid].clone();
    let mut last = anyhow::anyhow!("no servers");
    for attempt in 0..(servers.len() * 2).max(5) {
        task.check()?;
        // Everyone moves off a server that failed, not only this chunk.
        let server = &servers[turn.load(Ordering::Relaxed) % servers.len()];
        let result = async {
            let response = http
                .get(format!("{server}/{path}"))
                .send()
                .await?
                .error_for_status()?;
            anyhow::Ok(response.bytes().await?)
        }
        .await;
        let result = match result {
            Ok(bytes) => {
                let expected = expected.clone();
                tokio::task::spawn_blocking(move || decode_chunk(&bytes, &expected)).await?
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(data) => return Ok(data),
            Err(e) => {
                tracing::debug!(error = %e, attempt, "chunk failed");
                last = e;
                turn.fetch_add(1, Ordering::Relaxed);
                let wait = 200u64 << attempt.min(5);
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            }
        }
    }
    Err(last.context("downloading part of the game"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epic::manifest::Chunk;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    fn chunk_file(data: &[u8]) -> Vec<u8> {
        let mut out = 0xB1FE_3AA2u32.to_le_bytes().to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(66u32.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.resize(66, 0);
        out.extend(data);
        out
    }

    /// `(chunk, offset, size)`
    type Slice = (u32, u32, u32);

    /// Builds a manifest whose chunk `n` is `chunks[n - 1]`.
    fn build(chunks: &[Vec<u8>], files: &[(&str, &[Slice])]) -> Manifest {
        let mut m = Manifest {
            feature_level: 18,
            ..Manifest::default()
        };
        for (i, data) in chunks.iter().enumerate() {
            m.chunks.insert(
                [i as u32 + 1, 0, 0, 0],
                Chunk {
                    hash: i as u64 + 1,
                    sha1: sha1::Sha1::digest(data).into(),
                    download_size: data.len() as u64,
                },
            );
        }
        for (name, parts) in files {
            let mut whole = Vec::new();
            let parts = parts
                .iter()
                .map(|&(n, offset, size)| {
                    let (a, b) = (offset as usize, (offset + size) as usize);
                    whole.extend(&chunks[n as usize - 1][a..b]);
                    Part {
                        chunk: [n, 0, 0, 0],
                        offset,
                        size,
                    }
                })
                .collect();
            m.files.push(File {
                name: (*name).to_owned(),
                sha1: sha1::Sha1::digest(&whole).into(),
                parts,
            });
        }
        m
    }

    /// Serves chunks over HTTP and counts requests; the first answer fails.
    async fn serve(manifest: &Manifest, chunks: &[Vec<u8>]) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let files: HashMap<String, Vec<u8>> = (1..=chunks.len() as u32)
            .filter_map(|n| {
                let path = manifest.chunk_path(&[n, 0, 0, 0])?;
                Some((format!("/{path}"), chunk_file(&chunks[n as usize - 1])))
            })
            .collect();
        let hits = count.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![0; 4096];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = text.split(' ').nth(1).unwrap_or("").to_owned();
                let first = hits.fetch_add(1, Ordering::SeqCst) == 0;
                let (status, body) = match files.get(&path) {
                    Some(b) if !first => ("200 OK", b.clone()),
                    _ => ("503 Busy", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });
        (base, count)
    }

    #[tokio::test]
    async fn installs_updates_and_repairs() {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let chunks: Vec<Vec<u8>> = (0..4u8)
            .map(|n| (0..5000u32).map(|i| (i % 251) as u8 ^ n).collect())
            .collect();
        let v1 = build(
            &chunks,
            &[
                ("Game.exe", &[(1, 0, 5000), (2, 0, 100)]),
                ("Data/old.pak", &[(3, 0, 5000)]),
                ("Data/empty", &[]),
            ],
        );
        let (server, hits) = serve(&v1, &chunks).await;
        let servers = [server];
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("Game");
        let run = |m: Manifest, old: Option<Manifest>, verify: bool| {
            let (http, servers, dest) = (&http, &servers, &dest);
            async move { install(http, servers, m, old, dest, verify, &Task::detached()).await }
        };
        run(v1.clone(), None, false).await.unwrap();
        // Three chunks and the one retry.
        assert_eq!(hits.swap(1, Ordering::SeqCst), 4);
        assert_eq!(std::fs::read(dest.join("Data/old.pak")).unwrap(), chunks[2]);
        assert_eq!(std::fs::metadata(dest.join("Data/empty")).unwrap().len(), 0);

        // A new build that moves old.pak's piece and needs one new chunk.
        let v2 = build(
            &chunks,
            &[
                ("Game.exe", &[(1, 0, 5000), (2, 0, 100)]),
                ("Data/new.pak", &[(3, 0, 5000), (4, 0, 5000)]),
                ("Data/empty", &[]),
            ],
        );
        run(v2.clone(), Some(v1), false).await.unwrap();
        assert_eq!(hits.swap(1, Ordering::SeqCst), 2);
        assert!(!dest.join("Data/old.pak").exists());
        assert_eq!(
            std::fs::read(dest.join("Data/new.pak")).unwrap(),
            [chunks[2].clone(), chunks[3].clone()].concat()
        );

        // Damage of the same size is only found by a repair.
        std::fs::write(dest.join("Game.exe"), vec![0; 5100]).unwrap();
        run(v2.clone(), Some(v2.clone()), false).await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        run(v2.clone(), Some(v2.clone()), true).await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        assert_eq!(
            std::fs::read(dest.join("Game.exe")).unwrap()[..5000],
            chunks[0]
        );
        remove_files(&dest, ["data\\NEW.pak", "Data/empty"].into_iter());
        assert!(!dest.join("Data").exists() && dest.join("Game.exe").exists());
        let left: Vec<_> = std::fs::read_dir(&dest)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(PART))
            .collect();
        assert!(left.is_empty());
    }

    #[tokio::test]
    async fn refuses_files_outside() {
        let chunks = vec![vec![1u8; 10]];
        let m = build(&chunks, &[("../evil", &[(1, 0, 10)])]);
        let dir = tempfile::tempdir().unwrap();
        let http = reqwest::Client::new();
        let dest = dir.path().join("g");
        let err = install(
            &http,
            &["x".into()],
            m,
            None,
            &dest,
            false,
            &Task::detached(),
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("outside"), "{err:#}");
        assert!(!dir.path().join("evil").exists());
    }
}
