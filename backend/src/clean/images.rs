//! Makes images smaller without changing a pixel.

use std::io::Cursor;
use std::time::Duration;

use image::metadata::Orientation;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageFormat, ImageReader, Limits};

use super::log::Code;
use crate::poppler;

const TIMEOUT: Duration = Duration::from_secs(120);
/// Memory for the pixels of one image.
const MAX_BYTES: u64 = 256 << 20;
const MAX_SIDE: u32 = 30_000;

/// Type of an image, from its content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Jpeg,
    Png,
    Bmp,
    Tiff,
    /// Known, but left as it is.
    Other,
}

pub fn kind(data: &[u8]) -> Option<Kind> {
    Some(match image::guess_format(data).ok()? {
        ImageFormat::Jpeg => Kind::Jpeg,
        ImageFormat::Png => Kind::Png,
        // Two letters are not enough: this could be a text.
        ImageFormat::Bmp if data.get(6..10) == Some(&[0; 4]) => Kind::Bmp,
        ImageFormat::Bmp => return None,
        ImageFormat::Tiff => Kind::Tiff,
        _ => Kind::Other,
    })
}

/// Size of a content in an archive, where it is compressed if that helps.
pub fn packed(data: &[u8]) -> u64 {
    data.len().min(super::deflated(data)) as u64
}

/// The result for one image.
pub enum Smaller {
    /// The same format.
    Same(Vec<u8>),
    /// Now a PNG image.
    Png(Vec<u8>),
    /// Left as it was.
    No(Code),
}

struct Decoded {
    pixels: DynamicImage,
    profile: Option<Vec<u8>>,
    orientation: Orientation,
    original: ExtendedColorType,
}

fn decode(data: &[u8]) -> Option<Decoded> {
    // Images are untrusted.
    std::panic::catch_unwind(|| {
        let format = image::guess_format(data).ok()?;
        if format == ImageFormat::Tiff && !is_plain_tiff(data) {
            return None;
        }
        let mut reader = ImageReader::new(Cursor::new(data));
        reader.set_format(format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(MAX_BYTES);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().ok()?;
        if decoder.total_bytes() > MAX_BYTES {
            return None;
        }
        Some(Decoded {
            profile: decoder.icc_profile().ok()?,
            orientation: decoder.orientation().ok()?,
            original: decoder.original_color_type(),
            pixels: DynamicImage::from_decoder(decoder).ok()?,
        })
    })
    .ok()?
}

/// An image as it is shown, or `None` if it is damaged or too large.
pub fn open(data: &[u8]) -> Option<DynamicImage> {
    let mut image = decode(data)?;
    image.pixels.apply_orientation(image.orientation);
    Some(image.pixels)
}

/// Whether two images show exactly the same thing.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return true;
    }
    match (decode(a), decode(b)) {
        (Some(a), Some(b)) => same_pixels(&a, &b),
        _ => false,
    }
}

fn same_pixels(a: &Decoded, b: &Decoded) -> bool {
    let size = |d: &Decoded| (d.pixels.width(), d.pixels.height());
    if size(a) != size(b) || a.profile != b.profile || a.orientation != b.orientation {
        return false;
    }
    let count = a.pixels.width() as usize * a.pixels.height() as usize;
    match (Pixels::of(&a.pixels), Pixels::of(&b.pixels)) {
        (Some(a), Some(b)) => (0..count).all(|i| a.at(i) == b.at(i)),
        _ => false,
    }
}

/// The values of an image, whatever way they are kept.
enum Pixels<'a> {
    Small(&'a [u8], usize),
    Large(&'a [u16], usize),
}

impl<'a> Pixels<'a> {
    fn of(image: &'a DynamicImage) -> Option<Self> {
        let channels = usize::from(image.color().channel_count());
        match image {
            DynamicImage::ImageLuma8(i) => Some(Self::Small(i.as_raw(), channels)),
            DynamicImage::ImageLumaA8(i) => Some(Self::Small(i.as_raw(), channels)),
            DynamicImage::ImageRgb8(i) => Some(Self::Small(i.as_raw(), channels)),
            DynamicImage::ImageRgba8(i) => Some(Self::Small(i.as_raw(), channels)),
            DynamicImage::ImageLuma16(i) => Some(Self::Large(i.as_raw(), channels)),
            DynamicImage::ImageLumaA16(i) => Some(Self::Large(i.as_raw(), channels)),
            DynamicImage::ImageRgb16(i) => Some(Self::Large(i.as_raw(), channels)),
            DynamicImage::ImageRgba16(i) => Some(Self::Large(i.as_raw(), channels)),
            _ => None,
        }
    }

    /// Red, green, blue and opacity, on 16 bits.
    fn at(&self, index: usize) -> [u16; 4] {
        fn spread(values: &[u16]) -> [u16; 4] {
            match *values {
                [l] => [l, l, l, u16::MAX],
                [l, a] => [l, l, l, a],
                [r, g, b] => [r, g, b, u16::MAX],
                [r, g, b, a] => [r, g, b, a],
                _ => unreachable!("from 1 to 4 channels"),
            }
        }
        match self {
            Self::Large(values, n) => spread(&values[index * n..][..*n]),
            Self::Small(values, n) => {
                let mut large = [0; 4];
                for (large, small) in large.iter_mut().zip(&values[index * n..][..*n]) {
                    *large = u16::from(*small) * 257;
                }
                spread(&large[..*n])
            }
        }
    }
}

/// Looks for a smaller image that shows the same. `stored` is its size in the archive.
/// Another format is only used if `convert` allows it.
pub fn smaller(data: &[u8], stored: u64, convert: bool) -> Smaller {
    let Some(kind) = kind(data) else {
        return Smaller::No(Code::ImageFormat);
    };
    if kind == Kind::Other {
        return Smaller::No(Code::ImageFormat);
    }
    if matches!(kind, Kind::Bmp | Kind::Tiff) && !convert {
        return Smaller::No(Code::ImageName);
    }
    let Some(original) = decode(data) else {
        return Smaller::No(Code::ImageUnreadable);
    };
    // The reason is that of the format that the image has.
    let mut best: Option<(u64, Vec<u8>, bool)> = None;
    let mut reason = Code::ImageNotSmaller;
    let mut try_with = |new: Result<Vec<u8>, Code>, png: bool| {
        let new = match new {
            Ok(new) => new,
            Err(code) => {
                if !png || kind != Kind::Jpeg {
                    reason = code;
                }
                return;
            }
        };
        let size = packed(&new);
        let least = best.as_ref().map_or(stored, |(size, ..)| *size);
        if size >= least {
            return;
        }
        match decode(&new) {
            Some(decoded) if same_pixels(&original, &decoded) => best = Some((size, new, png)),
            _ => reason = Code::ImagePixels,
        }
    };
    match kind {
        Kind::Png => try_with(png(data), false),
        Kind::Jpeg => {
            let frame = frame(data);
            try_with(jpeg(data, frame.is_some_and(|f| f.progressive)), false);
            let plain = frame.is_some_and(|f| f.components < 4 && !f.described);
            if convert && plain {
                if let Some(new) = as_png(&original, Some(stored)) {
                    try_with(new, true);
                }
            }
        }
        Kind::Bmp => try_with(
            as_png(&original, None).unwrap_or(Err(Code::ImageFormat)),
            true,
        ),
        Kind::Tiff if tiff_pages(data) != Some(1) => return Smaller::No(Code::ImageFormat),
        Kind::Tiff => try_with(
            as_png(&original, None).unwrap_or(Err(Code::ImageFormat)),
            true,
        ),
        Kind::Other => {}
    }
    match best {
        Some((_, new, true)) => Smaller::Png(new),
        Some((_, new, false)) => Smaller::Same(new),
        None => Smaller::No(reason),
    }
}

fn png_options() -> oxipng::Options {
    oxipng::Options {
        // As it is: some programs show interlaced images as they arrive.
        interlace: None,
        timeout: Some(TIMEOUT),
        max_decompressed_size: Some(MAX_BYTES as usize),
        ..oxipng::Options::from_preset(4)
    }
}

fn png(data: &[u8]) -> Result<Vec<u8>, Code> {
    // An animation would need all its images to be compared.
    if png_chunks(data).any(|name| name == *b"acTL") {
        return Err(Code::ImageFormat);
    }
    let work = std::panic::catch_unwind(|| oxipng::optimize_from_memory(data, &png_options()));
    match work {
        Ok(Ok(new)) => Ok(new),
        _ => Err(Code::ImageUnreadable),
    }
}

fn png_chunks(data: &[u8]) -> impl Iterator<Item = [u8; 4]> + '_ {
    let mut at = 8;
    std::iter::from_fn(move || {
        let head = data.get(at..at + 8)?;
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        at = at.checked_add(length)?.checked_add(12)?;
        Some([head[4], head[5], head[6], head[7]])
    })
}

/// The same pixels as a PNG image, or nothing if a first try is far from `hoped`: most
/// photographs would take long for nothing.
fn as_png(image: &Decoded, hoped: Option<u64>) -> Option<Result<Vec<u8>, Code>> {
    use oxipng::{BitDepth, ColorType, RawImage};
    let known = matches!(
        image.original,
        ExtendedColorType::Cmyk8 | ExtendedColorType::Cmyk16
    );
    if known || image.orientation != Orientation::NoTransforms {
        return Some(Err(Code::ImageFormat));
    }
    let large = |values: &[u16]| values.iter().flat_map(|v| v.to_be_bytes()).collect();
    let grey = ColorType::Grayscale {
        transparent_shade: None,
    };
    let rgb = ColorType::RGB {
        transparent_color: None,
    };
    let (color, depth, values): (_, _, Vec<u8>) = match &image.pixels {
        DynamicImage::ImageLuma8(i) => (grey, BitDepth::Eight, i.as_raw().clone()),
        DynamicImage::ImageLumaA8(i) => (
            ColorType::GrayscaleAlpha,
            BitDepth::Eight,
            i.as_raw().clone(),
        ),
        DynamicImage::ImageRgb8(i) => (rgb, BitDepth::Eight, i.as_raw().clone()),
        DynamicImage::ImageRgba8(i) => (ColorType::RGBA, BitDepth::Eight, i.as_raw().clone()),
        DynamicImage::ImageLuma16(i) => (grey, BitDepth::Sixteen, large(i.as_raw())),
        DynamicImage::ImageLumaA16(i) => (
            ColorType::GrayscaleAlpha,
            BitDepth::Sixteen,
            large(i.as_raw()),
        ),
        DynamicImage::ImageRgb16(i) => (rgb, BitDepth::Sixteen, large(i.as_raw())),
        DynamicImage::ImageRgba16(i) => (ColorType::RGBA, BitDepth::Sixteen, large(i.as_raw())),
        _ => return Some(Err(Code::ImageFormat)),
    };
    let (width, height) = (image.pixels.width(), image.pixels.height());
    let work = std::panic::catch_unwind(|| {
        let mut raw = RawImage::new(width, height, color, depth, values).ok()?;
        if let Some(profile) = &image.profile {
            raw.add_icc_profile(profile);
        }
        if let Some(hoped) = hoped {
            let quick = oxipng::Options {
                timeout: Some(TIMEOUT),
                ..oxipng::Options::from_preset(0)
            };
            let first = raw.create_optimized_png(&quick).ok()?;
            if first.len() as u64 > hoped.saturating_mul(3) / 2 {
                return None;
            }
        }
        Some(raw.create_optimized_png(&png_options()))
    });
    match work {
        Ok(None) => None,
        Ok(Some(Ok(new))) => Some(Ok(new)),
        _ => Some(Err(Code::ImageUnreadable)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    components: u8,
    progressive: bool,
    /// Has data about the photograph, which a PNG image would lose.
    described: bool,
}

/// Reads the headers of a JPEG image.
fn frame(data: &[u8]) -> Option<Frame> {
    let mut at = 2;
    let mut described = false;
    loop {
        let mark = data.get(at..at + 4)?;
        if mark[0] != 0xFF {
            return None;
        }
        // Filling.
        if mark[1] == 0xFF {
            at += 1;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([mark[2], mark[3]]));
        match mark[1] {
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Some(Frame {
                    components: *data.get(at + 9)?,
                    progressive: matches!(mark[1], 0xC2 | 0xC6 | 0xCA | 0xCE),
                    described,
                })
            }
            0xDA => return None,
            // Exif, XMP and IPTC.
            0xE1 | 0xED => described = true,
            _ => {}
        }
        at += 2 + length;
    }
}

/// Writes the same data with better codes. `progressive` images stay so, and the others
/// too: some readers do not show them.
fn jpeg(data: &[u8], progressive: bool) -> Result<Vec<u8>, Code> {
    let mut arguments = vec!["-strict", "-copy", "all", "-optimize", "-maxmemory", "256M"];
    if progressive {
        arguments.push("-progressive");
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return Err(Code::ImageNoTool);
    };
    let max = data.len() as u64 * 2 + 4096;
    let work = poppler::run_whole("jpegtran", &arguments, data, max, TIMEOUT);
    runtime.block_on(work).map_err(|e| match e {
        poppler::PdfError::NoTool => Code::ImageNoTool,
        poppler::PdfError::File(_) => Code::ImageUnreadable,
    })
}

/// A number in a TIFF file, which tells the order of their bytes.
fn tiff_number(data: &[u8]) -> impl Fn(usize, usize) -> Option<usize> + '_ {
    let little = data.starts_with(b"II");
    move |at: usize, size: usize| -> Option<usize> {
        let bytes = data.get(at..at.checked_add(size)?)?;
        let add = |sum: usize, byte: &u8| sum << 8 | usize::from(*byte);
        Some(match little {
            true => bytes.iter().rev().fold(0, add),
            false => bytes.iter().fold(0, add),
        })
    }
}

/// Whether the first image of a TIFF file takes no more than its size to decode. It is made
/// of pieces, which could all name the same data, or a JPEG image much larger than what is
/// taken from it.
pub fn is_plain_tiff(data: &[u8]) -> bool {
    has_bounded_pieces(data).unwrap_or(false)
}

fn has_bounded_pieces(data: &[u8]) -> Option<bool> {
    const COMPRESSION: usize = 259;
    /// Of strips and of tiles.
    const LENGTHS: [usize; 2] = [279, 325];
    const SHORT: usize = 3;
    const LONG: usize = 4;
    /// None, fax, LZW and PackBits. These read a piece up to its declared length.
    const BOUNDED: [usize; 4] = [1, 4, 5, 32773];
    /// These read as far as their content tells.
    const DEFLATE: [usize; 2] = [8, 32946];
    /// Bytes that all their pieces can read together.
    const MAX_READ: usize = 32 << 30;

    let number = tiff_number(data);
    // The large variant has other sizes.
    if number(2, 2)? != 42 {
        return None;
    }
    let list = number(4, 4)?;
    let (mut pieces, mut total) = (0_usize, 0_usize);
    let mut is_deflate = false;
    for entry in (0..number(list, 2)?).map(|i| list + 2 + i * 12) {
        let (tag, kind, count) = (
            number(entry, 2)?,
            number(entry + 2, 2)?,
            number(entry + 4, 4)?,
        );
        if tag == COMPRESSION {
            let method = number(entry + 8, 2)?;
            is_deflate |= DEFLATE.contains(&method);
            if kind != SHORT || !(is_deflate || BOUNDED.contains(&method)) {
                return None;
            }
        } else if LENGTHS.contains(&tag) {
            let size = match kind {
                SHORT => 2,
                LONG => 4,
                _ => return None,
            };
            let values = match count.checked_mul(size)? <= 4 {
                true => entry + 8,
                false => number(entry + 8, 4)?,
            };
            for i in 0..count {
                total += number(values + i * size, size)?;
                if total > data.len() {
                    return None;
                }
            }
            pieces += count;
        }
    }
    Some(!is_deflate || pieces.checked_mul(data.len())? <= MAX_READ)
}

/// Number of images in a TIFF file.
fn tiff_pages(data: &[u8]) -> Option<usize> {
    let number = tiff_number(data);
    // The large variant has other sizes.
    if number(2, 2)? != 42 {
        return None;
    }
    let mut at = number(4, 4)?;
    let mut pages = 0;
    while at != 0 && pages < 2 {
        pages += 1;
        at = number(at + 2 + number(at, 2)? * 12, 4)?;
    }
    Some(pages)
}
