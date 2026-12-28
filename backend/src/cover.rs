//! Covers. They are stored as JPEG, like in Calibre, and at a reasonable size:
//! a list shows dozens of them.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, Rgb, RgbImage};

use crate::clean::images::is_plain_tiff;

const MAX_WIDTH: u32 = 1200;
const MAX_HEIGHT: u32 = 1600;
const MAX_DECODED_BYTES: u64 = 256 << 20;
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
    if reader.format() == Some(ImageFormat::Tiff) && !is_plain_tiff(data) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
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

/// Why a cover is not good enough. See docs/metadata.md.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flaw {
    Unreadable,
    Small,
    /// Too wide or too tall for a cover.
    Shape,
    Blank,
    /// A page of text, such as the first one of a PDF.
    Text,
}

/// In pixels, for the shorter and the longer side.
const SMALLEST: (u32, u32) = (150, 200);
/// Height divided by width.
const SHAPES: std::ops::RangeInclusive<f32> = 0.5..=2.5;
/// Lines of text from which it is a page and not a title.
const PAGE_LINES: usize = 15;

/// What is wrong with a cover, if something is.
pub fn flaw(data: &[u8]) -> Option<Flaw> {
    let image = std::panic::catch_unwind(|| open(data)?.decode().ok());
    let Some(image) = image.ok().flatten() else {
        return Some(Flaw::Unreadable);
    };
    let (width, height) = (image.width(), image.height());
    if width.min(height) < SMALLEST.0 || width.max(height) < SMALLEST.1 {
        return Some(Flaw::Small);
    }
    if !SHAPES.contains(&(height as f32 / width as f32)) {
        return Some(Flaw::Shape);
    }
    let image = on_white(&image.thumbnail(600, 800));
    if is_blank(&image) {
        return Some(Flaw::Blank);
    }
    is_page(&image).then_some(Flaw::Text)
}

fn light(Rgb(color): &Rgb<u8>) -> u8 {
    (color.map(u32::from).iter().sum::<u32>() / 3) as u8
}

/// Whether nearly all of it has the same colour.
fn is_blank(image: &RgbImage) -> bool {
    let paper = dominant(image);
    let is_ink = |Rgb(color): &&Rgb<u8>| {
        let gaps = color.iter().zip(paper).map(|(a, b)| a.abs_diff(b));
        gaps.max() > Some(40)
    };
    let ink = image.pixels().filter(is_ink).count();
    ink * 500 < image.pixels().len()
}

/// Whether it is dark text on light paper, in many lines.
fn is_page(image: &RgbImage) -> bool {
    let pixels = image.pixels().len();
    let is_vivid = |Rgb([r, g, b]): &&Rgb<u8>| r.max(g).max(b) - r.min(g).min(b) > 60;
    let paper = image.pixels().filter(|pixel| light(pixel) > 200).count();
    if image.pixels().filter(is_vivid).count() * 50 > pixels || paper * 2 < pixels {
        return false;
    }
    // How much ink each row has, if it goes through most of the page.
    let width = image.width() as usize;
    let rows = image.rows().map(|row| {
        let ink = row.enumerate().filter(|(_, pixel)| light(pixel) < 170);
        let places: Vec<usize> = ink.map(|(x, _)| x).collect();
        let span = places.last().unwrap_or(&0) - places.first().unwrap_or(&0);
        (places.len(), span * 2 > width)
    });
    let rows: Vec<(usize, bool)> = rows.collect();
    let inked: Vec<usize> = rows.iter().map(|r| r.0).filter(|ink| *ink > 0).collect();
    let mean = inked.iter().sum::<usize>() / inked.len().max(1);
    let (mut lines, mut in_line) = (0, false);
    for (ink, is_wide) in rows {
        if !in_line && ink > mean && is_wide {
            in_line = true;
            lines += 1;
        } else if ink * 2 < mean {
            in_line = false;
        }
    }
    lines >= PAGE_LINES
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
    // Only `decode` counts the image itself in the limit of memory.
    if decoder.total_bytes() > MAX_DECODED_BYTES {
        return None;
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
    fn images_inside_another_are_not_decoded() {
        let plain = image(ImageFormat::Tiff, 300, 400);
        assert!(from_image(&plain).is_some());
        // The entry of the compression: a short number, once.
        let entry = [3, 1, 3, 0, 1, 0, 0, 0];
        let at = plain.windows(8).position(|w| w == entry).unwrap();
        // The lengths of its pieces, and the same as Deflate.
        let tag = plain.windows(2).rposition(|w| w == [23, 1]).unwrap();
        for (place, value) in [(at + 8, 7), (at + 2, 4), (tag + 2, 5), (tag + 7, 9)] {
            let mut other = plain.clone();
            other[place] = value;
            assert!(is_plain_tiff(&plain) && !is_plain_tiff(&other));
            assert!(from_image(&other).is_none());
            assert!(crate::clean::images::open(&other).is_none());
        }
        for wrong in [
            &b"II*\0"[..],
            b"II+\0",
            b"MM\0*\xff\xff\xff\xff",
            &plain[..10],
        ] {
            assert!(!is_plain_tiff(wrong));
        }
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

    fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbImage::from_fn(width, height, |x, y| Rgb(pixel(x, y)))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn poor_covers_are_noticed() {
        let (white, black) = ([255; 3], [20; 3]);
        // Words of 40 pixels, in lines of 24 with as much between them.
        let word = |x: u32, y: u32| {
            let is_ink = y % 48 < 24 && x % 50 < 40 && !(x + y).is_multiple_of(3);
            is_ink && (100..1100).contains(&x)
        };
        let ink = |is_ink: bool| if is_ink { black } else { white };
        let drawing = |x: u32, y: u32| [(x * 2) as u8, y as u8, 90];
        for (image, expected) in [
            (png(600, 900, drawing), None),
            (png(900, 600, drawing), None),
            (png(150, 200, drawing), None),
            (png(100, 150, drawing), Some(Flaw::Small)),
            (png(1000, 300, drawing), Some(Flaw::Shape)),
            (png(300, 900, drawing), Some(Flaw::Shape)),
            (png(600, 900, |_, _| white), Some(Flaw::Blank)),
            (png(600, 900, |_, _| [30, 60, 90]), Some(Flaw::Blank)),
            // Dust of the scanner.
            (
                png(600, 900, |x, y| ink(x < 12 && y < 12)),
                Some(Flaw::Blank),
            ),
            (
                png(1200, 1600, |x, y| ink(word(x, y) && y > 100)),
                Some(Flaw::Text),
            ),
            // Only a title and an author, as many publishers do.
            (
                png(1200, 1600, |x, y| {
                    ink(word(x, y) && matches!(y, 200..=300 | 700..=900))
                }),
                None,
            ),
            // Comics in black and white.
            (
                png(1200, 1600, |x, y| {
                    ink(x % 400 < 12 || y % 500 < 12 || (x / 90 + y / 130) % 3 == 0)
                }),
                None,
            ),
            (b"no image".to_vec(), Some(Flaw::Unreadable)),
        ] {
            assert_eq!(flaw(&image), expected);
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
