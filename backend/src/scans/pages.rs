//! Finds the pages of a file that are only images, and gives these images.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use image::imageops::FilterType;
use image::DynamicImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::tesseract::limited;
use crate::archive::open_zip;
use crate::clean::images;
use crate::content::Content;
use crate::metadata::{open_package, zip_entry, zip_entry_within};
use crate::poppler::{self, Input, PdfError};
use crate::sources::plain;
use crate::text::{attribute_values, hrefs, percent_decode, resolve, visible_chars, MAX_CHAPTERS};
use crate::xml;

const TIMEOUT: Duration = Duration::from_secs(300);
const MAX_BYTES: u64 = 64 << 20;
/// More than this is not a book.
const MAX_PAGES: usize = 20_000;
/// Longest side of the images to read, in pixels.
const MAX_SIDE: f64 = 5000.0;
const MIN_SIDE: f64 = 1500.0;
/// What Tesseract reads best, in dots per inch.
const DENSITY: f64 = 300.0;
/// Pages read first: those with the title and the rights, and the last ones.
const FIRST: usize = 12;
const LAST: usize = 4;

/// A page to read.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// From 1.
    pub page: i32,
    pub location: Value,
    pub side: i32,
    pub is_garbled: bool,
    pub may_be_picture: bool,
}

/// Whether a page is among those that are read first.
pub fn is_end(index: usize, total: usize) -> bool {
    index < FIRST || index + LAST >= total
}

// ----- PDF --------------------------------------------------------------

pub async fn of_pdf(file: &Content) -> Result<Vec<Found>, PdfError> {
    let last = MAX_PAGES.to_string();
    let run = |tool, arguments: Vec<&'static str>| async move {
        poppler::run(tool, &arguments, file, MAX_BYTES, TIMEOUT)
            .await
            .map(|output| String::from_utf8_lossy(&output).into_owned())
    };
    let sizes = async {
        let arguments = ["-f", "1", "-l", &last, "-"];
        let output = poppler::run("pdfinfo", &arguments, file, MAX_BYTES, TIMEOUT).await?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    };
    let (sizes, pictures, text) = tokio::join!(
        sizes,
        run("pdfimages", vec!["-list", "-"]),
        run("pdftotext", vec!["-q", "-enc", "UTF-8", "-", "-"]),
    );
    // A page without any image can have a garbled text.
    let sizes = sizes?;
    let text = match text {
        Err(e) if e.is_passing() => return Err(e),
        text => text.unwrap_or_default(),
    };
    let pictures = match pictures {
        Ok(list) => list,
        Err(e) if e.is_passing() => return Err(e),
        Err(e) => {
            // Its scans are then only known by their lack of text.
            tracing::warn!(error = ?e, "the images of a PDF cannot be listed");
            String::new()
        }
    };
    // Thousands of pages can take a while.
    let work = move || choose(&page_sizes(&sizes), &covered(&pictures), &text);
    let found = tokio::task::spawn_blocking(work).await;
    found.map_err(|e| PdfError::File(e.into()))
}

/// Width and height of each page, in points.
pub fn page_sizes(info: &str) -> Vec<(f64, f64)> {
    let sizes = info.lines().filter_map(|line| {
        let mut words = line.strip_prefix("Page ")?.split_whitespace();
        let (_, "size:") = (words.next()?, words.next()?) else {
            return None;
        };
        let width = words.next()?.parse().ok()?;
        let height = words.nth(1)?.parse().ok()?;
        Some((width, height))
    });
    sizes.take(MAX_PAGES).collect()
}

/// Area covered by the images of each page, in square points.
pub fn covered(list: &str) -> HashMap<usize, f64> {
    let mut areas = HashMap::new();
    for line in list.lines().skip(2) {
        let cells: Vec<&str> = line.split_whitespace().collect();
        // Page, number, type, width, height, and later the density of both.
        let number = |i: usize| cells.get(i).and_then(|cell| cell.parse::<f64>().ok());
        let is_shown = matches!(cells.get(2), Some(&("image" | "stencil")));
        let (Some(page), Some(width), Some(height)) = (number(0), number(3), number(4)) else {
            continue;
        };
        // An image inside the page has no number of its own.
        let density = 12 - usize::from(cells.get(10) == Some(&"[inline]"));
        let (Some(x), Some(y)) = (number(density), number(density + 1)) else {
            continue;
        };
        if is_shown && x > 0.0 && y > 0.0 {
            *areas.entry(page as usize).or_default() += (width / x * 72.0) * (height / y * 72.0);
        }
    }
    areas
}

fn choose(sizes: &[(f64, f64)], covered: &HashMap<usize, f64>, text: &str) -> Vec<Found> {
    let texts: Vec<&str> = text.split('\u{c}').take(sizes.len()).collect();
    let mut with_text = 0;
    let mut found = Vec::new();
    for (index, (width, height)) in sizes.iter().enumerate() {
        let page = index + 1;
        let text = texts.get(index).copied().unwrap_or_default();
        let is_garbled = is_garbled(text);
        let chars = visible_chars(text);
        let share = covered.get(&page).unwrap_or(&0.0) / (width * height).max(1.0);
        // Libraries add a line of their own to the pages that they scan.
        let is_image = share > 0.5 && chars < 50 || share > 0.8 && chars < 200;
        if is_garbled || is_image {
            let side = width.max(*height) / 72.0 * DENSITY;
            found.push(Found {
                page: page as i32,
                location: json!({ "page": page }),
                side: side.clamp(MIN_SIDE, MAX_SIDE).round() as i32,
                is_garbled,
                may_be_picture: !is_garbled,
            });
        } else if chars >= 100 {
            with_text += 1;
        }
    }
    let has_text = with_text * 2 > sizes.len();
    for page in &mut found {
        page.may_be_picture &= has_text;
    }
    found
}

/// Whether a text is only what fonts that hide their letters give: control and private
/// characters, or letters that are not those of any language.
pub fn is_garbled(text: &str) -> bool {
    let is_wrong = |c: char| {
        c == '\u{fffd}'
            || matches!(c, '\u{e000}'..='\u{f8ff}')
            || c.is_control() && !c.is_whitespace()
    };
    let visible: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let wrong = visible.iter().filter(|c| is_wrong(**c)).count();
    if visible.len() >= 20 && wrong * 10 > visible.len() {
        return true;
    }
    // Other alphabets are not known well enough.
    let latin = visible.iter().filter(|c| c.is_ascii()).count();
    if latin * 10 < visible.len() * 8 {
        return false;
    }
    let letters = plain(text);
    let letters = letters.chars().filter(char::is_ascii_lowercase);
    let (common, total) = letters.fold((0, 0), |(common, total), c| {
        (common + usize::from("eainstro".contains(c)), total + 1)
    });
    // They are at least half of the letters in the languages of Europe.
    total >= 200 && common * 10 < total * 4
}

/// A page of a PDF as a grey image, in the PNM format.
pub async fn draw(file: impl Into<Input<'_>>, page: i32, side: i32) -> Result<Vec<u8>, PdfError> {
    let (page, side) = (page.to_string(), side.to_string());
    let tool = [
        "pdftoppm",
        "-q",
        "-gray",
        "-scale-to",
        &side,
        "-f",
        &page,
        "-l",
        &page,
        "-",
    ];
    limited(&tool, file, MAX_BYTES).await
}

// ----- EPUB -------------------------------------------------------------

/// A picture of a chapter that has nearly no text.
struct Picture {
    location: Value,
    path: String,
}

const MAX_CHAPTER_BYTES: usize = 16 << 20;

/// What can be read of a file in total: images take as much room once out of the archive,
/// and pages of text a few times more.
fn budget(file: &[u8]) -> u64 {
    2 * file.len() as u64 + (256 << 20)
}

/// These pictures in the order of reading, and whether most chapters have text.
fn pictures(file: &[u8]) -> Result<(Vec<Picture>, bool)> {
    let mut zip = open_zip(file).map_err(|_| anyhow!("not an EPUB"))?;
    let (folder, package) = open_package(&mut zip)?;
    let package = xml::parse(&package).context("package document")?;
    let named = |name: &'static str| {
        package
            .descendants()
            .filter(move |n| n.is_element() && n.tag_name().name() == name)
    };
    let hrefs = hrefs(&package);
    let mut budget = budget(file);
    let mut read = HashSet::new();
    let mut found = Vec::new();
    let (mut with_text, mut chapters) = (0, 0);
    for (spine, item) in named("itemref").enumerate().take(MAX_CHAPTERS) {
        if found.len() >= MAX_PAGES {
            break;
        }
        let Some(href) = item.attribute("idref").and_then(|id| hrefs.get(id)) else {
            continue;
        };
        let path = resolve(&folder, href);
        if !read.insert(path.clone()) {
            continue;
        }
        let Ok(content) = zip_entry_within(&mut zip, &path, &mut budget) else {
            continue;
        };
        chapters += 1;
        let location = json!({ "spine": spine, "href": href, "offset": 0 });
        if images::kind(&content).is_some() {
            found.push(Picture { location, path });
            continue;
        }
        // No chapter without text is this long.
        if content.len() > MAX_CHAPTER_BYTES {
            with_text += 1;
            continue;
        }
        let (html, _, _) = encoding_rs::UTF_8.decode(&content);
        if visible_chars(&crate::text::plain(&html)) >= 50 {
            with_text += 1;
            continue;
        }
        let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
        let sources = attribute_values(&html, &[("img", "src"), ("image", "href")]);
        let sources = sources.into_iter();
        let sources = sources.filter(|source| source.len() <= crate::text::MAX_HREF_BYTES);
        for source in sources.take(MAX_PAGES - found.len()) {
            let path = match source.strip_prefix('/') {
                Some(whole) => percent_decode(whole),
                None => resolve(parent, &source),
            };
            let location = location.clone();
            found.push(Picture { location, path });
        }
    }
    Ok((found, with_text * 2 > chapters))
}

pub fn of_epub(file: &[u8]) -> Result<Vec<Found>> {
    let (pictures, has_text) = pictures(file)?;
    let mut zip = open_zip(file).map_err(|_| anyhow!("not an EPUB"))?;
    let mut budget = budget(file);
    // The same picture can be on several pages.
    let mut sizes: HashMap<String, Option<(u32, u32)>> = HashMap::new();
    let mut size = |path: &str| {
        // Larger ones are not drawn, and some decoders copy the whole file.
        let mut room = budget.min(MAX_BYTES);
        let before = room;
        let content = zip_entry_within(&mut zip, path, &mut room);
        budget -= before - room;
        let content = content.ok()?;
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&content));
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(MAX_BYTES);
        reader.limits(limits);
        reader.with_guessed_format().ok()?.into_dimensions().ok()
    };
    let mut found = Vec::new();
    for (index, picture) in pictures.into_iter().enumerate() {
        let known = sizes.get(&picture.path).copied();
        let known = known.unwrap_or_else(|| {
            let found = size(&picture.path);
            sizes.insert(picture.path.clone(), found);
            found
        });
        let Some((width, height)) = known else {
            continue;
        };
        // Logos and ornaments.
        if width.min(height) < 400 || width.max(height) < 600 {
            continue;
        }
        let side = f64::from(width.max(height));
        found.push(Found {
            page: index as i32 + 1,
            location: picture.location,
            side: side.clamp(MIN_SIDE, MAX_SIDE) as i32,
            is_garbled: false,
            may_be_picture: has_text,
        });
    }
    Ok(found)
}

/// Pictures of an EPUB as grey images. Their places are the same as when they were found,
/// even if the file was cleaned since.
pub fn draw_epub(file: &[u8], wanted: &[(i32, i32)]) -> Result<Vec<Result<Vec<u8>>>> {
    let (pictures, _) = pictures(file)?;
    let mut zip = open_zip(file).map_err(|_| anyhow!("not an EPUB"))?;
    let mut draw = |page: i32, side: i32| {
        let picture = usize::try_from(page - 1).ok().and_then(|i| pictures.get(i));
        let picture = picture.context("the picture is gone")?;
        let content = zip_entry(&mut zip, &picture.path, MAX_BYTES)?;
        let image = images::open(&content).context("the picture cannot be read")?;
        let longest = image.width().max(image.height());
        let side = side.unsigned_abs();
        let image = DynamicImage::from(image.into_luma8());
        let image = match longest.cmp(&side) {
            Ordering::Equal => image,
            Ordering::Less => image.resize(side, side, FilterType::Triangle),
            // The other way needs far more memory than the picture itself.
            Ordering::Greater => image.thumbnail(side, side),
        };
        let grey = image.into_luma8();
        let mut out = format!("P5\n{} {}\n255\n", grey.width(), grey.height()).into_bytes();
        out.extend_from_slice(grey.as_raw());
        Ok(out)
    };
    Ok(wanted
        .iter()
        .map(|(page, side)| draw(*page, *side))
        .collect())
}

/// Whether an image looks like a page: most of it has the shade of the paper.
pub fn looks_like_page(image: &[u8]) -> bool {
    // The header, and what comes after it, which hardly counts.
    let mut shades = [0usize; 256];
    for shade in image.iter().skip(20).step_by(7) {
        shades[usize::from(*shade)] += 1;
    }
    let total: usize = shades.iter().sum();
    let widest = shades.windows(40).map(|near| near.iter().sum::<usize>());
    widest.max().unwrap_or(0) * 2 > total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_images_without_text_are_read() {
        let sizes = page_sizes(
            "Title: Page 1\nPages: 6\nPage    1 size:  595.28 x 841.89 pts (A4)\n\
             Page    1 rot:   0\nPage    2 size:  595.28 x 841.89 pts (A4)\n\
             Page    3 size:  595.28 x 841.89 pts (A4)\nPage    4 size:  595 x 842 pts\n\
             Page    5 size:  595 x 842 pts\nPage    6 size:  9000 x 100 pts\n",
        );
        assert_eq!(sizes.len(), 6);
        // The second page is made of two strips, and the fifth only has a small image.
        let covered = covered(
            "page   num  type   width height color comp bpc  enc interp  object ID x-ppi y-ppi size ratio\n\
             ----------------------------------------------------------------------------------------\n\
             \x20  1     0 image    1240  1754  gray    1   8  jpeg   no        10  0   150   150  100K 5%\n\
             \x20  2     1 stencil  1240   877  -       1   1  ccitt  no        11  0   150   150  10K 5%\n\
             \x20  2     2 image    1240   877  gray    1   1  ccitt  no        12  0   150   150  10K 5%\n\
             \x20  2     3 smask    9999  9999  gray    1   1  ccitt  no        13  0   150   150  10K 5%\n\
             \x20  5     4 image     200   200  gray    1   8  jpeg   no        14  0   150   150  1K 5%\n\
             \x20  6     5 image     900    10  gray    1   8  jpeg   no  [inline]     7     7  1K 5%\n",
        );
        let long = "Une vraie page de texte. ".repeat(12);
        let text = format!("Scanned by a library\u{c}\u{c}{long}\u{c}\u{c}\u{c}\u{c}");
        let found = choose(&sizes, &covered, &text);
        let pages: Vec<(i32, i32)> = found.iter().map(|f| (f.page, f.side)).collect();
        assert_eq!(pages, [(1, 3508), (2, 3508), (6, 5000)]);
        assert!(found.iter().all(|f| !f.may_be_picture && !f.is_garbled));
        // An illustration in a book that has text.
        let text = format!("\u{c}{long}\u{c}{long}\u{c}{long}\u{c}{long}\u{c}{long}");
        let found = choose(&sizes, &covered, &text);
        assert_eq!(found.len(), 1);
        assert!(found[0].may_be_picture);
    }

    #[test]
    fn a_text_whose_letters_are_unknown_is_garbled() {
        assert!(is_garbled(&"\u{12}\u{98}\u{87} ".repeat(20)));
        assert!(is_garbled(&"\u{e012}\u{e034}\u{e035} ".repeat(20)));
        // Each letter is another one.
        let shifted = "7KH TXLFN EURZQ IR[ MXPSV RYHU WKH OD]\\ GRJ DQG UXQV DZD\\ IURP LW ";
        assert!(is_garbled(&shifted.repeat(6)));
        for fine in [
            "Il était une fois, à l’extrémité du bourg, un « naïf » artisan. ",
            "THE QUICK BROWN FOX, 12 % OF 1,234.50 AND MR. SMITH-JONES. ",
            "12.5 14 88 1999 2004 17 3.14 0.5 ",
            "Die Mädchen lachten, McDonald rief: z. B. so! ",
            "Привет, это обычная русская книга о море. ",
            "",
        ] {
            assert!(!is_garbled(&fine.repeat(10)), "{fine}");
        }
        assert!(!is_garbled("\u{12}"));
    }

    #[test]
    fn photographs_do_not_look_like_pages() {
        let header = b"P5\n1000 100\n255\n".to_vec();
        let page = (0..100_000).map(|i| if i % 10 == 0 { 20 } else { 240 + (i % 7) as u8 });
        assert!(looks_like_page(&[header.clone(), page.collect()].concat()));
        let photograph = (0..100_000).map(|i| (i % 256) as u8);
        assert!(!looks_like_page(&[header, photograph.collect()].concat()));
    }

    #[test]
    fn the_ends_are_read_first() {
        let ends: Vec<usize> = (0..300).filter(|i| is_end(*i, 300)).collect();
        assert_eq!(ends.len(), 16);
        assert_eq!(ends[11..13], [11, 296]);
        assert!((0..10).all(|i| is_end(i, 10)));
    }

    #[test]
    fn an_epub_has_a_limited_number_of_pictures() {
        use std::io::Write;
        let image = b"\x89PNG\r\n\x1a\n";
        let many = |n: usize| "<img src='x'/>".repeat(n).into_bytes();
        let chapters = [
            many(MAX_PAGES - 1),
            image.to_vec(),
            image.to_vec(),
            many(100),
        ];
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        let mut add = |name: &str, content: &[u8]| {
            zip.start_file(name, options).unwrap();
            zip.write_all(content).unwrap();
        };
        add(
            "META-INF/container.xml",
            b"<container><rootfiles><rootfile full-path='p.opf'/></rootfiles></container>",
        );
        let (mut items, mut spine) = (String::new(), String::new());
        for (i, chapter) in chapters.iter().enumerate() {
            items += &format!("<item id='c{i}' href='{i}'/>");
            spine += &format!("<itemref idref='c{i}'/>");
            add(&i.to_string(), chapter);
        }
        let package =
            format!("<package><manifest>{items}</manifest><spine>{spine}</spine></package>");
        add("p.opf", package.as_bytes());
        let file = zip.finish().unwrap().into_inner();
        assert_eq!(pictures(&file).unwrap().0.len(), MAX_PAGES);
    }
}
