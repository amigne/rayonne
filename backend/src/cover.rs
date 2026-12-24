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

fn open(data: &[u8]) -> Option<ImageReader<Cursor<&[u8]>>> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    Some(reader)
}

/// The colour one remembers of a cover, or `None` if it cannot be read.
pub fn color(data: &[u8]) -> Option<[u8; 3]> {
    std::panic::catch_unwind(|| {
        let image = open(data)?.decode().ok()?.thumbnail(64, 64);
        Some(dominant(&on_white(&image)))
    })
    .ok()?
}

/// Average of the most present group of similar colours. Vivid ones count more:
/// a drawing says more about a cover than the paper around it.
fn dominant(image: &RgbImage) -> [u8; 3] {
    // Weight, number of pixels and sum of their colours, for each group.
    let mut groups = vec![(0, 0, [0; 3]); 8 * 8 * 8];
    for Rgb(color) in image.pixels() {
        let [r, g, b] = color.map(u32::from);
        let vivid = r.max(g).max(b) - r.min(g).min(b);
        let group = &mut groups[(r / 32 * 64 + g / 32 * 8 + b / 32) as usize];
        group.0 += 48 + vivid;
        group.1 += 1;
        for (sum, value) in group.2.iter_mut().zip([r, g, b]) {
            *sum += value;
        }
    }
    let (_, pixels, sum) = groups.into_iter().max_by_key(|g| g.0).unwrap_or_default();
    sum.map(|sum: u32| (sum / pixels.max(1)) as u8)
}

fn convert(data: &[u8]) -> Option<Vec<u8>> {
    let reader = open(data)?;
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
    fn colors_are_those_of_the_drawing() {
        let png = |pixel: fn(u32, u32) -> [u8; 3]| {
            let mut out = Cursor::new(Vec::new());
            RgbImage::from_fn(100, 150, |x, y| Rgb(pixel(x, y)))
                .write_to(&mut out, ImageFormat::Png)
                .unwrap();
            color(out.get_ref())
        };
        assert_eq!(png(|_, _| [255; 3]), Some([255; 3]));
        assert_eq!(png(|_, _| [0; 3]), Some([0; 3]));
        // A third of red on white paper, but not a thin line.
        assert_eq!(
            png(|x, _| [[200, 0, 0], [255; 3]][usize::from(x > 33)]),
            Some([200, 0, 0])
        );
        assert_eq!(
            png(|x, _| [[200, 0, 0], [255; 3]][usize::from(x > 3)]),
            Some([255; 3])
        );
        assert_eq!(color(b"not an image"), None);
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
