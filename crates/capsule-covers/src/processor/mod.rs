use crate::config::{DISCORD_MAX_DIMENSION, MAX_IMAGE_BYTES};
use image::{DynamicImage, GenericImageView};
use std::{
    fs::File,
    io::{BufRead, BufReader, Cursor, Seek},
    path::Path,
};

pub fn process(bytes: &[u8], max_dimension: u32) -> Option<image::RgbaImage> {
    Some(resize_to_square(decode_bytes(bytes)?, max_dimension))
}

pub fn decode_bytes(bytes: &[u8]) -> Option<DynamicImage> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    decode(Cursor::new(bytes))
}

pub fn decode_file(path: &Path, max_bytes: usize) -> Option<DynamicImage> {
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > max_bytes.min(MAX_IMAGE_BYTES) as u64 {
        return None;
    }
    decode(BufReader::new(file))
}

fn decode(mut input: impl BufRead + Seek) -> Option<DynamicImage> {
    let header = image::io::Reader::new(&mut input)
        .with_guessed_format()
        .ok()?;
    let format = header.format()?;
    let (w, h) = header.into_dimensions().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16_000_000 {
        return None;
    }
    input.rewind().ok()?;
    let mut reader = image::io::Reader::with_format(input, format);
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    reader.limits(limits);
    reader.decode().ok()
}

pub fn resize_to_square(img: DynamicImage, side: u32) -> image::RgbaImage {
    let (width, height) = img.dimensions();

    if width == side && height == side {
        return img.into_rgba8();
    }
    let edge = width.min(height);
    let square = img.view((width - edge) / 2, (height - edge) / 2, edge, edge);
    image::imageops::resize(&*square, side, side, image::imageops::FilterType::Lanczos3)
}

pub fn is_valid_for_discord(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };

    if parsed.scheme() != "https" {
        return false;
    }

    let host = match parsed.host_str() {
        Some(h) => h,
        None => return false,
    };

    let allowed_hosts = [
        "lh3.googleusercontent.com",
        "lh3.google.com",
        "i.scdn.co",
        "is1-ssl.mzstatic.com",
        "is2-ssl.mzstatic.com",
        "is3-ssl.mzstatic.com",
        "is4-ssl.mzstatic.com",
        "coverartarchive.org",
        "cdn.discordapp.com",
    ];

    if allowed_hosts.contains(&host) {
        return true;
    }

    host.ends_with(".mzstatic.com")
        || host.ends_with(".scdn.co")
        || host.ends_with(".spotify.com")
        || host.ends_with(".apple.com")
        || host.ends_with(".music.apple.com")
        || host.ends_with(".googleusercontent.com")
        || host.ends_with(".dzcdn.net")
        || host.ends_with(".archive.org")
}

pub fn to_discord_dimensions(img: DynamicImage) -> image::RgbaImage {
    resize_to_square(img, DISCORD_MAX_DIMENSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_and_memory_decoders_agree_and_enforce_file_limit()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cached.img");
        let image = DynamicImage::new_rgba8(64, 31);
        image.save_with_format(&path, image::ImageFormat::Png)?;
        let bytes = std::fs::read(&path)?;
        assert_eq!(decode_file(&path, bytes.len()), Some(image));
        assert_eq!(decode_file(&path, bytes.len()), decode_bytes(&bytes));
        assert!(decode_file(&path, bytes.len() - 1).is_none());
        Ok(())
    }

    #[test]
    fn resize_preserves_aspect_ratio_and_crops_to_square() {
        let img = DynamicImage::new_rgba8(200, 100);
        let result = resize_to_square(img, 100);
        assert_eq!(result.width(), 100);
        assert_eq!(result.height(), 100);
    }

    #[test]
    fn exact_size_reuses_the_pixel_buffer() {
        let img = image::RgbaImage::new(512, 512);
        let pixels = img.as_ptr();
        let result = resize_to_square(DynamicImage::ImageRgba8(img), 512);
        assert_eq!(pixels, result.as_ptr());
    }

    #[test]
    fn validates_discord_allowed_hosts() {
        assert!(is_valid_for_discord(
            "https://lh3.googleusercontent.com/cover.jpg"
        ));
        assert!(is_valid_for_discord("https://i.scdn.co/image/cover"));
        assert!(is_valid_for_discord(
            "https://is1-ssl.mzstatic.com/album/600x600bb.jpg"
        ));
        assert!(is_valid_for_discord(
            "https://coverartarchive.org/release/abc/front-500.jpg"
        ));
        assert!(!is_valid_for_discord("http://example.com/cover.jpg"));
        assert!(!is_valid_for_discord("https://example.com/cover.jpg"));
    }

    #[test]
    fn rejects_oversized_images() {
        let large_pixels = vec![0u8; 5000 * 5000 * 4];
        assert!(process(&large_pixels, 512).is_none());
    }
}
