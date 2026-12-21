use super::{Message, background};
use iced::{Task, widget::image::Handle};
use image::GenericImageView;
use lofty::{
    file::AudioFile,
    picture::PictureType,
    prelude::{Accessor, TaggedFileExt},
    probe::Probe,
};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub(super) struct Sleeve {
    pub cover: Handle,
    pub source_url: Option<String>,
}

#[derive(Default, Debug, Clone)]
pub(super) struct Details {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<std::time::Duration>,
    pub art: Option<Sleeve>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    File(PathBuf),
    YouTube(capsule::providers::youtube::VideoId),
    Remote(String),
}
pub(super) enum Request<'a> {
    File(Option<&'a Path>),
    YouTube(&'a capsule::providers::youtube::Track),
    Imported(&'a capsule::imports::ImportedTrack),
}
impl Key {
    fn matches(&self, request: &Request<'_>) -> bool {
        match (self, request) {
            (Self::File(current), Request::File(Some(path))) => current == path,
            (Self::YouTube(id), Request::YouTube(track)) => id == &track.id,
            (Self::Remote(key), Request::Imported(track)) => {
                key.split_once(':')
                    == Some((
                        track.origin.platform.as_str(),
                        track.origin.external_id.as_str(),
                    ))
            }
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct Artwork {
    key: Option<Key>,
    pending: bool,
    remote: Option<std::sync::Arc<capsule::covers::Service>>,
    pub(super) tint: Option<background::Tint>,
    pub details: Option<Details>,
    pub error: Option<String>,
}
impl Artwork {
    pub(super) fn attach_service(&mut self, service: std::sync::Arc<capsule::covers::Service>) {
        self.remote = Some(service);
    }
    pub(super) fn youtube_cover_url(
        &self,
        id: &capsule::providers::youtube::VideoId,
    ) -> Option<&str> {
        if !matches!(&self.key, Some(Key::YouTube(current)) if current == id) {
            return None;
        }
        self.details.as_ref()?.art.as_ref()?.source_url.as_deref()
    }

    pub(super) fn file_details(&self, path: &Path) -> Option<&Details> {
        if matches!(&self.key, Some(Key::File(current)) if current == path) {
            self.details.as_ref()
        } else {
            None
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.pending
    }
    pub(super) fn sync(&mut self, request: Option<Request<'_>>) -> Task<Message> {
        if (self.pending || self.details.is_some() || self.error.is_some())
            && let (Some(key), Some(request)) = (&self.key, &request)
            && key.matches(request)
        {
            return Task::none();
        }
        let key = match &request {
            Some(Request::File(Some(path))) => Some(Key::File(path.to_path_buf())),
            Some(Request::YouTube(track)) => Some(Key::YouTube(track.id.clone())),
            Some(Request::Imported(track)) => Some(Key::Remote(format!(
                "{}:{}",
                track.origin.platform.as_str(),
                track.origin.external_id
            ))),
            _ => None,
        };
        if self.key != key {
            self.key = key;
            self.details = None;
            self.tint = None;
            self.error = None;
        }
        if self.pending || self.details.is_some() || self.error.is_some() {
            return Task::none();
        }
        let Some(key) = self.key.clone() else {
            return Task::none();
        };
        let remote = match request {
            Some(Request::YouTube(t)) => Some(t.clone()),
            _ => None,
        };
        let mut imported = match request {
            Some(Request::Imported(track)) => Some(track.clone()),
            _ => None,
        };
        self.pending = true;
        let service = self.remote.clone();
        Task::perform(
            async move {
                if let Some(track) = remote {
                    return (key, youtube_details(track, service).await);
                }
                if let Some(track) = imported.as_mut() {
                    match capsule::imports::artwork_url(
                        track,
                        &capsule::imports::Cancellation::default(),
                    )
                    .await
                    {
                        Ok(url) => track.metadata.artwork_url = url,
                        Err(error) => return (key, Err(error)),
                    }
                }
                let job_key = key.clone();
                let result = tokio::task::spawn_blocking(move || -> Result<Details, String> {
                    if let Some(track) = imported {
                        let metadata = track.metadata;
                        let art = metadata
                            .artwork_url
                            .as_deref()
                            .map(|url| remote_cover(&CoverClient, url, 512))
                            .transpose()?
                            .flatten();
                        return Ok(Details {
                            title: Some(metadata.title),
                            artist: Some(metadata.artists.join(" & ")),
                            album: metadata.album,
                            duration: metadata.duration_ms.map(std::time::Duration::from_millis),
                            art: art.map(|cover| Sleeve {
                                cover,
                                source_url: None,
                            }),
                        });
                    }
                    if let Key::File(path) = job_key {
                        Ok(read(&path))
                    } else {
                        Ok(Details::default())
                    }
                })
                .await
                .map_err(|e| format!("Could not load artwork: {e}"))
                .and_then(|r| r);
                (key, result)
            },
            |(key, result)| Message::Artwork(key, result),
        )
    }
    pub(super) fn received(&mut self, key: &Key, result: Result<Details, String>) {
        self.pending = false;
        if self.key.as_ref() == Some(key) {
            match result {
                Ok(details) => {
                    self.tint = details
                        .art
                        .as_ref()
                        .and_then(|art| background::tint(&art.cover));
                    self.details = Some(details);
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
}

async fn youtube_details(
    track: capsule::providers::youtube::Track,
    service: Option<std::sync::Arc<capsule::covers::Service>>,
) -> Result<Details, String> {
    let native_url = if track
        .thumbnail
        .as_deref()
        .is_some_and(capsule::providers::youtube::is_album_cover_url)
    {
        None
    } else {
        tokio::time::timeout(
            std::time::Duration::from_secs(4),
            capsule::providers::youtube::album_cover(&track.id),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
    };

    let (track, mut art) = tokio::task::spawn_blocking(move || {
        let art = youtube_sleeve(&CoverClient, &track, native_url.as_deref(), 512);
        (track, art)
    })
    .await
    .map_err(|error| error.to_string())?;

    if !matches!(&art, Ok(Some(sleeve)) if sleeve.source_url.is_some())
        && let Some(cover) = resolve_catalog(&track, service).await
    {
        art = Ok(Some(cover));
    }

    Ok(Details {
        title: Some(track.title),
        artist: Some(track.artist),
        album: track.album,
        duration: track.duration,
        art: art?,
    })
}

async fn resolve_catalog(
    track: &capsule::providers::youtube::Track,
    service: Option<std::sync::Arc<capsule::covers::Service>>,
) -> Option<Sleeve> {
    let service = service?;
    let artist = track.artist.trim().trim_end_matches(" - Topic");
    let duration_ms = track.duration.map(|d| d.as_millis() as u64);
    let cover = service
        .resolve(&track.title, artist, None, duration_ms, 512)
        .await?;
    let (width, height) = (cover.image.width(), cover.image.height());
    Some(Sleeve {
        cover: Handle::from_rgba(width, height, cover.image.into_raw()),
        source_url: Some(cover.url),
    })
}

pub(super) fn youtube_cover(
    client: &CoverClient,
    track: &capsule::providers::youtube::Track,
    side: u32,
) -> Result<Option<Handle>, String> {
    Ok(youtube_sleeve(client, track, None, side)?.map(|art| art.cover))
}

fn youtube_sleeve(
    client: &CoverClient,
    track: &capsule::providers::youtube::Track,
    album_cover: Option<&str>,
    side: u32,
) -> Result<Option<Sleeve>, String> {
    for url in album_cover.into_iter().chain(track.thumbnail.as_deref()) {
        if let Ok(Some(art)) = remote_sleeve(client, url, side) {
            return Ok(Some(art));
        }
    }
    remote_sleeve(client, &track.id.thumbnail_url(), side)
}

pub(super) fn remote_cover(
    client: &CoverClient,
    url: &str,
    side: u32,
) -> Result<Option<Handle>, String> {
    Ok(remote_sleeve(client, url, side)?.map(|art| art.cover))
}

pub(super) struct CoverClient;
static COVER_HTTP: std::sync::OnceLock<Result<reqwest::blocking::Client, String>> =
    std::sync::OnceLock::new();
static COVER_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::VecDeque<(String, u32, Sleeve)>>,
> = std::sync::OnceLock::new();
const COVER_CACHE_BYTES: usize = 32 * 1024 * 1024;

fn cover_bytes(side: u32) -> usize {
    let side = usize::try_from(side).unwrap_or(usize::MAX / 4);
    side.saturating_mul(side).saturating_mul(4)
}

fn remote_sleeve(_: &CoverClient, url: &str, side: u32) -> Result<Option<Sleeve>, String> {
    let cache =
        COVER_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()));
    if let Ok(entries) = cache.lock()
        && let Some((_, _, sleeve)) = entries
            .iter()
            .find(|(cached_url, cached_side, _)| cached_url == url && *cached_side == side)
    {
        return Ok(Some(sleeve.clone()));
    }
    let client = COVER_HTTP
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(4))
                .timeout(std::time::Duration::from_secs(12))
                .pool_idle_timeout(std::time::Duration::from_secs(90))
                .tcp_keepalive(std::time::Duration::from_secs(60))
                .pool_max_idle_per_host(8)
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(String::to_owned)?;
    let response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let size = response.content_length().unwrap_or_default();
    if size > MAX_BYTES as u64 {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(size as usize + 1);
    response
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let album_url = capsule::covers::is_valid_for_discord(url).then_some(url);
    let Some(sleeve) = decode_sleeve(&bytes, side, true, album_url) else {
        return Ok(None);
    };
    if let Ok(mut entries) = cache.lock() {
        entries.push_back((url.to_owned(), side, sleeve.clone()));
        let mut total = entries
            .iter()
            .map(|(_, side, _)| cover_bytes(*side))
            .sum::<usize>();
        while total > COVER_CACHE_BYTES && entries.len() > 1 {
            if let Some((_, side, _)) = entries.pop_front() {
                total = total.saturating_sub(cover_bytes(side));
            }
        }
    }
    Ok(Some(sleeve))
}

const MAX_BYTES: usize = 12 * 1024 * 1024;

/// Remote frames are cropped from letterboxed sources, so baked-in bars and
/// side padding have to go before the square crop.
fn thumbnail(bytes: &[u8], side: u32, letterboxed: bool) -> Option<Sleeve> {
    decode_sleeve(bytes, side, letterboxed, None)
}

fn decode_sleeve(
    bytes: &[u8],
    side: u32,
    letterboxed: bool,
    album_url: Option<&str>,
) -> Option<Sleeve> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let source = capsule::covers::processor::decode_bytes(bytes)?;
    Some(make_sleeve(source, side, letterboxed, album_url))
}

fn make_sleeve(
    source: image::DynamicImage,
    side: u32,
    letterboxed: bool,
    album_url: Option<&str>,
) -> Sleeve {
    let (w, h) = source.dimensions();
    let album_url = album_url.filter(|_| w == h);
    let (left, top, width, height) = if letterboxed && album_url.is_none() {
        content_bounds(&source)
    } else {
        (0, 0, w, h)
    };
    let edge = width.min(height);
    let rgba = if w == side && h == side && edge == side {
        source.into_rgba8()
    } else if w == h && edge == w {
        source
            .resize_exact(side, side, image::imageops::FilterType::Triangle)
            .into_rgba8()
    } else {
        let square = source.view(
            left + (width - edge) / 2,
            top + (height - edge) / 2,
            edge,
            edge,
        );
        image::imageops::resize(&*square, side, side, image::imageops::FilterType::Triangle)
    };
    Sleeve {
        cover: Handle::from_rgba(side, side, rgba.into_raw()),
        source_url: album_url.map(str::to_owned),
    }
}

/// YouTube's 4:3 thumbnails bake black bars into the frame. Trimming them first
/// makes the following square crop land on the artwork instead of keeping the
/// bars and the side padding they leave behind.
fn content_bounds(source: &image::DynamicImage) -> (u32, u32, u32, u32) {
    let (width, height) = source.dimensions();
    let dark = |x: u32, y: u32| {
        let pixel = source.get_pixel(x, y).0;
        pixel[0] < 16 && pixel[1] < 16 && pixel[2] < 16
    };
    let mut top = 0;
    while top < height && (0..width).all(|x| dark(x, top)) {
        top += 1;
    }
    let mut bottom = height;
    while bottom > top && (0..width).all(|x| dark(x, bottom - 1)) {
        bottom -= 1;
    }
    let mut left = 0;
    while left < width && (top..bottom).all(|y| dark(left, y)) {
        left += 1;
    }
    let mut right = width;
    while right > left && (top..bottom).all(|y| dark(right - 1, y)) {
        right -= 1;
    }
    let (cropped_width, cropped_height) = (right - left, bottom - top);
    // A genuinely dark cover keeps most of its frame; only trim clear bars.
    if cropped_width * 2 < width || cropped_height * 2 < height {
        return (0, 0, width, height);
    }
    (left, top, cropped_width, cropped_height)
}

pub(super) fn image_file(path: &Path, side: u32) -> Option<Handle> {
    let source = capsule::covers::processor::decode_file(path, MAX_BYTES)?;
    Some(make_sleeve(source, side, false, None).cover)
}

fn folder_art(dir: &Path, side: u32) -> Option<Sleeve> {
    [
        "cover.jpg",
        "cover.png",
        "folder.jpg",
        "folder.png",
        "front.jpg",
        "front.png",
    ]
    .iter()
    .find_map(|name| {
        let source = capsule::covers::processor::decode_file(&dir.join(name), MAX_BYTES)?;
        Some(make_sleeve(source, side, false, None))
    })
}

fn packet_duration(path: &Path) -> Option<std::time::Duration> {
    use symphonia::core::{errors::Error, io::MediaSourceStream, probe::Hint, units::TimeBase};
    let stream = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .format(&hint, stream, &Default::default(), &Default::default())
        .ok()?
        .format;
    let track = format.default_track()?;
    let (id, start) = (track.id, track.codec_params.start_ts);
    let clock = track.codec_params.time_base.or_else(|| {
        Some(TimeBase::new(
            1,
            track.codec_params.sample_rate.filter(|rate| *rate > 0)?,
        ))
    })?;
    let mut end = start;
    loop {
        match format.next_packet() {
            Ok(p) if p.track_id() == id => end = end.max(p.ts().saturating_add(p.dur())),
            Ok(_) => {}
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => return None,
        }
    }
    let time = clock.calc_time(end.checked_sub(start)?);
    Some(
        std::time::Duration::from_secs(time.seconds)
            + std::time::Duration::from_secs_f64(time.frac),
    )
}

pub(super) fn read(path: &Path) -> Details {
    read_details(path, 512, true)
}

pub(super) fn cover(path: &Path, side: u32) -> Option<Handle> {
    read_details(path, side, false).art.map(|art| art.cover)
}

fn read_details(path: &Path, side: u32, resolve_duration: bool) -> Details {
    let mut result = Details::default();
    if let Some(tagged) = Probe::open(path).ok().and_then(|probe| probe.read().ok()) {
        result.duration = Some(tagged.properties().duration());
        let tags = || tagged.primary_tag().into_iter().chain(tagged.tags());
        result.title = tags().find_map(|t| t.title().map(|s| s.into_owned()));
        result.artist = tags().find_map(|t| t.artist().map(|s| s.into_owned()));
        result.album = tags().find_map(|t| t.album().map(|s| s.into_owned()));
        let pictures = || tagged.tags().iter().flat_map(|t| t.pictures());
        result.art = pictures()
            .filter(|p| p.pic_type() == PictureType::CoverFront)
            .chain(pictures().filter(|p| p.pic_type() != PictureType::CoverFront))
            .find_map(|p| thumbnail(p.data(), side, false));
    }
    if resolve_duration && result.duration.is_none_or(|d| d.is_zero()) {
        result.duration = std::panic::catch_unwind(|| packet_duration(path))
            .ok()
            .flatten();
    }
    if result.art.is_none() {
        result.art = path.parent().and_then(|dir| folder_art(dir, side));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_tracks_while_loading_retries_after_stale_completion() {
        let mut art = Artwork::default();
        let first = Path::new("first.wav");
        let second = Path::new("second.wav");
        let _ = art.sync(Some(Request::File(Some(first))));
        let _ = art.sync(Some(Request::File(Some(second))));
        art.received(&Key::File(first.into()), Ok(Details::default()));
        assert!(art.details.is_none());
        let _ = art.sync(Some(Request::File(Some(second))));
        assert!(art.loading());
        art.received(&Key::File(second.into()), Ok(Details::default()));
        let _ = art.sync(Some(Request::File(Some(second))));
        assert!(!art.loading());
        assert!(art.file_details(second).is_some());
    }

    #[test]
    fn worker_failure_is_reported_once_and_cleared_on_track_change() {
        let mut artwork = Artwork::default();
        let first = Path::new("first.wav");
        let second = Path::new("second.wav");
        let _ = artwork.sync(Some(Request::File(Some(first))));
        artwork.received(
            &Key::File(first.to_path_buf()),
            Err("worker cancelled".into()),
        );
        assert_eq!(artwork.error.as_deref(), Some("worker cancelled"));
        let _ = artwork.sync(Some(Request::File(Some(first))));
        assert!(!artwork.pending);
        let _ = artwork.sync(Some(Request::File(Some(second))));
        assert!(artwork.error.is_none() && artwork.pending);
    }

    #[test]
    fn folder_thumbnail_survives_missing_embedded_art_and_corrupt_cover() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let song = dir.path().join("Song.wav");
        std::fs::write(&song, include_bytes!("../../assets/stereo-check.wav"))?;
        assert_eq!(
            packet_duration(&song),
            Some(std::time::Duration::from_secs(4))
        );
        assert!(read(&song).art.is_none());
        std::fs::write(dir.path().join("cover.jpg"), b"broken")?;
        std::fs::write(
            dir.path().join("folder.png"),
            include_bytes!("../../assets/logo.png"),
        )?;
        assert!(read(&song).art.is_some());
        assert!(matches!(
            cover(&song, 64),
            Some(Handle::Rgba {
                width: 64,
                height: 64,
                ..
            })
        ));
        Ok(())
    }
}

#[cfg(test)]
mod youtube_art_tests {
    use super::*;

    #[test]
    fn only_square_source_images_get_an_album_url() -> image::ImageResult<()> {
        let url = "https://lh3.googleusercontent.com/album";
        let decode = |width, height| {
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgba8(width, height)
                .write_to(&mut png, image::ImageOutputFormat::Png)?;
            Ok::<_, image::ImageError>(decode_sleeve(png.get_ref(), 32, true, Some(url)).unwrap())
        };
        assert_eq!(decode(12, 8)?.source_url, None);
        assert_eq!(decode(8, 8)?.source_url.as_deref(), Some(url));
        Ok(())
    }

    #[test]
    fn letterboxed_remote_frames_lose_their_bars_and_side_padding() {
        let mut frame = ::image::RgbaImage::new(480, 360);
        for (x, y, pixel) in frame.enumerate_pixels_mut() {
            *pixel = if !(45..315).contains(&y) {
                ::image::Rgba([0, 0, 0, 255])
            } else if !(105..375).contains(&x) {
                ::image::Rgba([180, 20, 40, 255])
            } else {
                ::image::Rgba([60, 120, 200, 255])
            };
        }
        let mut png = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::ImageRgba8(frame)
            .write_to(&mut png, ::image::ImageFormat::Png)
            .expect("PNG frame");
        let sleeve = thumbnail(png.get_ref(), 64, true).expect("trimmed cover");
        let Handle::Rgba { pixels, .. } = sleeve.cover else {
            panic!("RGBA cover")
        };
        assert!(
            pixels[2] > 150 && pixels[0] < 120,
            "the corner is the blue subject, not a bar or padding: {pixels:?}"
        );
        let middle = (32 * 64 + 32) * 4;
        assert!(pixels[middle + 2] > 150 && pixels[middle] < 120);
    }

    #[test]
    fn webp_thumbnails_decode_into_real_artwork() {
        let sleeve = thumbnail(include_bytes!("../../tests/fixtures/cover.webp"), 32, false)
            .expect("WebP cover");
        assert!(matches!(
            sleeve.cover,
            Handle::Rgba {
                width: 32,
                height: 32,
                ..
            }
        ));
    }

    #[test]
    #[ignore = "requires YouTube artwork network"]
    fn youtube_thumbnail_fallback_loads_without_metadata_url() {
        let track = capsule::providers::youtube::Track {
            id: "V_Ydoe4Q-Gg".to_owned().try_into().unwrap(),
            title: "Weird Fishes".into(),
            artist: "Radiohead".into(),
            album: None,
            thumbnail: None,
            duration: None,
        };
        assert!(
            youtube_cover(&CoverClient, &track, 128)
                .expect("YouTube artwork request")
                .is_some()
        );
    }
}
