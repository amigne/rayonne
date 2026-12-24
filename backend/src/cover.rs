//! Covers. They are stored as JPEG, like in Calibre, and at a reasonable size:
//! a list shows dozens of them.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, Rgb, RgbImage};

const MAX_WIDTH: u32 = 1200;
const MAX_HEIGHT: u32 = 1600;
/// JPEG images up to this size are kept as they are.
const MAX_KEPT_BYTES: usize = 1 << 20;

/// Makes a cover from an image found in a book, or `None` if it cannot be read.
pub fn from_image(data: &[u8]) -> Option<Vec<u8>> {
    // Images are untrusted, and a book without a cover is better than none.
    std::panic::catch_unwind(|| convert(data)).ok()?
}

fn convert(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let is_jpeg = reader.format() == Some(ImageFormat::Jpeg);

    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let fits = width <= MAX_WIDTH && height <= MAX_HEIGHT;
    if is_jpeg && fits && data.len() <= MAX_KEPT_BYTES {
        return Some(data.to_vec());
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);

    // Of a long strip (webtoon), only the top makes a cover.
    let (width, height) = (image.width(), image.height());
    if height / 3 > width {
        image = image.crop_imm(0, 0, width, width * 3 / 2);
    }
    if image.width() > MAX_WIDTH || image.height() > MAX_HEIGHT {
        image = image.thumbnail(MAX_WIDTH, MAX_HEIGHT);
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&on_white(&image))
        .ok()?;
    Some(out)
}

/// JPEG has no transparency.
fn on_white(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let image = image.to_rgba8();
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(u32::from);
        Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a)) / 255) as u8))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::image;

    fn size(data: &[u8]) -> (u32, u32) {
        let reader = ImageReader::with_format(Cursor::new(data), ImageFormat::Jpeg);
        reader.into_dimensions().unwrap()
    }

    #[test]
    fn covers_become_small_jpegs() {
        let small = image(ImageFormat::Jpeg, 300, 400);
        assert_eq!(from_image(&small).unwrap(), small);
        for (format, from, to) in [
            (ImageFormat::Jpeg, (3000, 4000), (1200, 1600)),
            (ImageFormat::Png, (300, 400), (300, 400)),
            (ImageFormat::WebP, (2400, 1200), (1200, 600)),
            (ImageFormat::Gif, (300, 400), (300, 400)),
            (ImageFormat::Png, (800, 9000), (800, 1200)),
        ] {
            let cover = from_image(&image(format, from.0, from.1)).unwrap();
            assert_eq!(size(&cover), to, "{format:?}");
        }
    }

    #[test]
    fn unreadable_and_huge_images_are_ignored() {
        assert!(from_image(b"not an image").is_none());
        let png = image(ImageFormat::Png, 300, 400);
        assert!(from_image(&png[..png.len() / 2]).is_none());
        // A few bytes that would fill the memory.
        let mut huge = png.clone();
        huge[16..24].copy_from_slice(&[0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF]);
        assert!(from_image(&huge).is_none());
    }
}
