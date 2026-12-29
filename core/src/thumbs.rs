//! Image thumbnail generation with encrypted-at-rest caching.
use crate::crypto::{self, MasterKey};
use crate::{Error, Result};
use image::codecs::jpeg::JpegEncoder;
use std::io::Cursor;
use std::path::Path;

pub const THUMB_MAX_DIM: u32 = 256;
pub const THUMB_MAX_SOURCE_BYTES: u64 = 50 * 1024 * 1024;
const THUMB_AAD: &[u8] = b"stowage/thumb/v1";

pub fn is_image_name(name: &str) -> bool {
    let ext = name
        .rsplit('.')
        .next()
        .filter(|e| *e != name)
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp")
    )
}

/// Decode an image buffer, downscale to fit within `THUMB_MAX_DIM`, and encode as JPEG.
pub fn generate_thumbnail(bytes: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| Error::Corrupt(format!("invalid image for thumbnail: {e}")))?;
    let thumb = img.thumbnail(THUMB_MAX_DIM, THUMB_MAX_DIM).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(Cursor::new(&mut out), 78);
    encoder
        .encode_image(&thumb)
        .map_err(|e| Error::Other(format!("thumbnail encode failed: {e}")))?;
    Ok(out)
}

fn thumb_path(cache_dir: &Path, blob: &str) -> std::path::PathBuf {
    cache_dir.join("thumbs").join(format!("{blob}.bin"))
}

pub fn save_thumbnail(
    cache_dir: &Path,
    blob: &str,
    key: Option<&MasterKey>,
    jpeg: &[u8],
) -> Result<()> {
    let path = thumb_path(cache_dir, blob);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let stored = match key {
        Some(k) => crypto::seal(k, THUMB_AAD, jpeg),
        None => jpeg.to_vec(),
    };
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, stored)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn load_thumbnail(cache_dir: &Path, blob: &str, key: Option<&MasterKey>) -> Option<Vec<u8>> {
    let raw = std::fs::read(thumb_path(cache_dir, blob)).ok()?;
    match key {
        Some(k) => crypto::open(k, THUMB_AAD, &raw).ok(),
        None => Some(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn sample_png(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([(x % 256) as u8, (y % 256) as u8, 128]);
        }
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn recognizes_supported_image_extensions() {
        assert!(is_image_name("photo.JPG"));
        assert!(is_image_name("banner.webp"));
        assert!(!is_image_name("report.pdf"));
        assert!(!is_image_name("Makefile"));
    }

    #[test]
    fn generates_bounded_jpeg_thumbnail_and_rejects_garbage() {
        let png = sample_png(640, 320);
        let jpeg = generate_thumbnail(&png).unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert!(decoded.width() <= THUMB_MAX_DIM);
        assert!(decoded.height() <= THUMB_MAX_DIM);
        assert!(generate_thumbnail(b"not an image").is_err());
    }

    #[test]
    fn encrypted_thumbnail_cache_round_trips_and_blocks_wrong_key() {
        let dir = std::env::temp_dir().join(format!("cirro-thumb-{}", crypto::random_id()));
        let key = crypto::random::<32>();
        let wrong = crypto::random::<32>();
        let jpeg = generate_thumbnail(&sample_png(128, 128)).unwrap();

        save_thumbnail(&dir, "blobA", Some(&key), &jpeg).unwrap();
        assert_eq!(
            load_thumbnail(&dir, "blobA", Some(&key)).as_deref(),
            Some(jpeg.as_slice())
        );
        assert!(load_thumbnail(&dir, "blobA", Some(&wrong)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
