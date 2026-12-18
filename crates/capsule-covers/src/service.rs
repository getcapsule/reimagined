use crate::cache::{CacheEntry, CoverCache, CoverKey};
use crate::config::{CACHE_TTL, MAX_IMAGE_BYTES, REQUEST_TIMEOUT, USER_AGENT};
use crate::processor;
use crate::provider::Provider;
use reqwest::Client;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct Cover {
    pub url: String,
    pub image: image::RgbaImage,
}
pub struct Service {
    http: Client,
    provider: Provider,
    cache: CoverCache,
    images: PathBuf,
}

impl Service {
    pub fn new(http: Client, data_dir: &Path) -> Result<Self, crate::Error> {
        let cache = CoverCache::open(data_dir)?;
        let images = data_dir.join("cover-images");
        std::fs::create_dir_all(&images)?;
        Ok(Self {
            provider: Provider::new(http.clone()),
            http,
            cache,
            images,
        })
    }

    pub async fn resolve(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_ms: Option<u64>,
        side: u32,
    ) -> Option<Cover> {
        if title.trim().is_empty() || artist.trim().is_empty() {
            return None;
        }
        let key = CoverKey::new(title, artist, album, duration_ms);
        let cached = self.cached_url(&key);
        if let Some(url) = &cached
            && let Some(image) = self.load_image(&key, side).await
        {
            return Some(Cover {
                url: url.clone(),
                image,
            });
        }
        let candidates: Vec<String> = match cached {
            Some(url) => vec![url],
            None => self
                .provider
                .candidates(title, artist, duration_ms)
                .await
                .iter()
                .map(str::to_owned)
                .collect(),
        };
        for url in candidates {
            let Some(bytes) = self.fetch(&url).await else {
                continue;
            };
            let path = self.image_path(&key);
            let image = tokio::task::spawn_blocking(move || {
                let image = processor::process(&bytes, side)?;
                let _ = std::fs::write(path, &bytes);
                Some(image)
            })
            .await
            .ok()
            .flatten();
            let Some(image) = image else {
                continue;
            };
            self.store_url(&key, &url);
            return Some(Cover { url, image });
        }
        None
    }

    fn cached_url(&self, key: &CoverKey) -> Option<String> {
        let entry = self.cache.get(key).ok()??;
        if entry.is_expired(CACHE_TTL) {
            return None;
        }
        entry.url
    }

    fn store_url(&self, key: &CoverKey, url: &str) {
        let entry = CacheEntry::new(Some(url.to_owned()));
        let _ = self.cache.set(key, &entry);
    }

    async fn load_image(&self, key: &CoverKey, side: u32) -> Option<image::RgbaImage> {
        let path = self.image_path(key);
        tokio::task::spawn_blocking(move || {
            let source = processor::decode_file(&path, MAX_IMAGE_BYTES)?;
            Some(processor::resize_to_square(source, side))
        })
        .await
        .ok()
        .flatten()
    }

    async fn fetch(&self, url: &str) -> Option<Vec<u8>> {
        let mut response = self
            .http
            .get(url)
            .header("User-Agent", USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let size = response.content_length().unwrap_or_default();
        if size > MAX_IMAGE_BYTES as u64 {
            return None;
        }
        let mut bytes = Vec::with_capacity(size as usize);
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > MAX_IMAGE_BYTES - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        (!bytes.is_empty()).then_some(bytes)
    }

    fn image_path(&self, key: &CoverKey) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        key.to_storage_key().hash(&mut hasher);
        self.images.join(format!("{:016x}.img", hasher.finish()))
    }
}
