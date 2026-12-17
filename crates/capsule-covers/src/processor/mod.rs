use crate::config::{DISCORD_MAX_DIMENSION, MAX_IMAGE_BYTES};
use image::{DynamicImage, GenericImageView};
use std::io::Cursor;

pub fn process(bytes: &[u8], max_dimension: u32) -> Option<image::RgbaImage> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }

    let reader = || {
        image::io::Reader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()
    };

    let (w, h) = reader()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16_000_000 {
        return None;
    }

    let source = reader()?.decode().ok()?;
    Some(resize_to_square(source, max_dimension))
}

pub fn resize_to_square(img: DynamicImage, side: u32) -> image::RgbaImage {
    let (width, height) = img.dimensions();

    let scale = side as f64 / width.min(height) as f64;
    let new_width = (width as f64 * scale).round().max(side as f64) as u32;
    let new_height = (height as f64 * scale).round().max(side as f64) as u32;

    let resized = image::imageops::resize(
        &img,
        new_width,
        new_height,
        image::imageops::FilterType::Lanczos3,
    );

    let offset_x = new_width.saturating_sub(side) / 2;
    let offset_y = new_height.saturating_sub(side) / 2;

    image::imageops::crop_imm(
        &resized,
        offset_x,
        offset_y,
        side.min(new_width),
        side.min(new_height),
    )
    .to_image()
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
    fn resize_preserves_aspect_ratio_and_crops_to_square() {
        let img = DynamicImage::new_rgba8(200, 100);
        let result = resize_to_square(img, 100);
        assert_eq!(result.width(), 100);
        assert_eq!(result.height(), 100);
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
