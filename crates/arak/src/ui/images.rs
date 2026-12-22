//! Pictures from the stores: fetched once, kept on disk, shown at the size
//! they are needed.
//!
//! A library can hold a thousand covers of a megabyte each when decoded, so
//! they are scaled down off the interface thread and only the ones in recent
//! use stay in memory.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use sha1::{Digest as _, Sha1};
use tokio::sync::Semaphore;

const KEEP: usize = 220;
const MAX_BYTES: u64 = 24 << 20;

enum Entry {
    Loading,
    Ready(TextureHandle, u64),
    Failed,
}

pub enum Picture {
    Loading,
    Ready(TextureHandle),
    None,
}

pub struct Images {
    dir: PathBuf,
    runtime: tokio::runtime::Handle,
    http: reqwest::Client,
    entries: Arc<Mutex<HashMap<(String, u32), Entry>>>,
    /// Steam and Epic both slow down eager clients.
    gate: Arc<Semaphore>,
    clock: u64,
}

impl Images {
    pub fn new(dir: PathBuf, runtime: tokio::runtime::Handle, http: reqwest::Client) -> Self {
        Self {
            dir,
            runtime,
            http,
            entries: Arc::default(),
            gate: Arc::new(Semaphore::new(8)),
            clock: 0,
        }
    }

    /// Call once per frame, before asking for pictures.
    pub fn tick(&mut self) {
        self.clock += 1;
        let mut entries = self.entries.lock().expect("images lock");
        let ready = entries
            .values()
            .filter(|e| matches!(e, Entry::Ready(..)))
            .count();
        if ready > KEEP {
            let clock = self.clock;
            entries.retain(|_, e| !matches!(e, Entry::Ready(_, used) if *used + 2 < clock));
        }
    }

    /// The picture at `url`, no wider than `width` pixels.
    pub fn get(&self, ctx: &egui::Context, url: &str, width: u32) -> Picture {
        let key = (url.to_owned(), width);
        let mut entries = self.entries.lock().expect("images lock");
        match entries.get_mut(&key) {
            Some(Entry::Ready(texture, used)) => {
                *used = self.clock;
                return Picture::Ready(texture.clone());
            }
            Some(Entry::Loading) => return Picture::Loading,
            Some(Entry::Failed) => return Picture::None,
            None => {}
        }
        if !url.starts_with("https://") {
            entries.insert(key, Entry::Failed);
            return Picture::None;
        }
        entries.insert(key.clone(), Entry::Loading);
        drop(entries);

        let file = self.dir.join(hex::encode(Sha1::digest(url.as_bytes())));
        let (http, gate, map, ctx, clock) = (
            self.http.clone(),
            self.gate.clone(),
            self.entries.clone(),
            ctx.clone(),
            self.clock,
        );
        self.runtime.spawn(async move {
            let entry = match load(&http, &gate, &key.0, file, width).await {
                Ok(image) => {
                    let options = TextureOptions {
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..TextureOptions::LINEAR
                    };
                    Entry::Ready(ctx.load_texture(&key.0, image, options), clock + 2)
                }
                Err(e) => {
                    tracing::debug!(url = key.0, "no picture: {e:#}");
                    Entry::Failed
                }
            };
            map.lock().expect("images lock").insert(key, entry);
            ctx.request_repaint();
        });
        Picture::Loading
    }
}

async fn load(
    http: &reqwest::Client,
    gate: &Semaphore,
    url: &str,
    file: PathBuf,
    width: u32,
) -> anyhow::Result<ColorImage> {
    let bytes = match tokio::fs::read(&file).await {
        Ok(bytes) => bytes,
        Err(_) => {
            let _turn = gate.acquire().await?;
            let response = http.get(url).send().await?.error_for_status()?;
            anyhow::ensure!(
                response.content_length().unwrap_or(0) <= MAX_BYTES,
                "too large"
            );
            let bytes = response.bytes().await?.to_vec();
            arak_core::paths::write_atomic(&file, &bytes, false)?;
            bytes
        }
    };
    tokio::task::spawn_blocking(move || {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        reader.limits(limits);
        let mut picture = reader.with_guessed_format()?.decode()?;
        if picture.width() > width {
            let height = (u64::from(picture.height()) * u64::from(width)
                / u64::from(picture.width()))
            .max(1) as u32;
            picture = picture.resize_exact(width, height, image::imageops::FilterType::CatmullRom);
        }
        let rgba = picture.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        anyhow::Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
    })
    .await?
}
