//! The images of a file that someone can choose as its cover. See docs/metadata.md.

use std::collections::HashSet;
use std::fs::{DirBuilder, Permissions};
use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
use std::path::PathBuf;

use axum::body::Bytes;
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::apart::{self, Task};
use crate::archive::{damaged, open_zip};
use crate::clean::images;
use crate::comic::{blocking, Comic};
use crate::content::Content;
use crate::cover::{self, Flaw};
use crate::error::AppError;
use crate::metadata::{self, only_image, open_package, told, zip_entry_within, Zip};
use crate::scans::pages::{covered, page_sizes};
use crate::text::{attribute_values, hrefs, resolve, MAX_CHAPTERS, MAX_HREF_BYTES};
use crate::xml;

/// What is read in an EPUB, once decompressed.
const MAX_READ: u64 = 256 << 20;
/// Images that turn out to be ornaments, before giving up.
const MAX_TRIES: usize = 50;
const MAX_LIST: u64 = 16 << 20;
/// Of an image taken out of a PDF.
const MAX_IMAGE: u64 = 64 << 20;
/// Of the images of the same page of a PDF, which are all drawn.
const MAX_PIXELS: u64 = 60_000_000;
const MAX_IMAGES: usize = 100;

/// What an image is in its file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// The cover that the file names.
    Named,
    FirstPage,
    FirstImage,
}

/// JPEG images that can replace a cover, each with what it is. One is only there once.
#[derive(Debug, Default)]
pub struct Found(pub Vec<(Vec<Place>, Vec<u8>)>);

impl Found {
    pub fn add(&mut self, places: &[Place], image: Option<Vec<u8>>) {
        let Some(image) = image else { return };
        match self.0.iter_mut().find(|(_, known)| *known == image) {
            Some((known, _)) => {
                let new = places.iter().filter(|place| !known.contains(place));
                let new: Vec<Place> = new.copied().collect();
                known.extend(new);
            }
            None => self.0.push((places.to_vec(), image)),
        }
    }
}

/// How they go from one process to the other.
type Sent = Vec<(Place, String)>;

/// The images of a file of this format. There are none in a file that cannot be read.
pub async fn find(format: &str, file: &Content) -> Result<Found, AppError> {
    let format = match metadata::supported(format) {
        Ok("PDF") => return of_pdf(file).await,
        Ok(format) => format,
        Err(_) => return Ok(Found::default()),
    };
    let sent: anyhow::Result<Sent> = apart::read_or_tell(Task::Inside(format), file).await?;
    let mut found = Found::default();
    for (place, image) in sent.unwrap_or_default() {
        found.add(&[place], hex::decode(image).ok());
    }
    Ok(found)
}

/// Those of an EPUB or of a comic, in the process that reads files.
pub fn of_archive(format: &str, data: Bytes) -> Result<Sent, AppError> {
    let (named, first) = match format {
        "EPUB" => of_epub(&data)?,
        _ => of_comic(data)?,
    };
    let sent = |place, image: Option<Vec<u8>>| image.map(|image| (place, hex::encode(image)));
    let all = [sent(Place::Named, named), sent(Place::FirstImage, first)];
    Ok(all.into_iter().flatten().collect())
}

/// An image that is not only an ornament.
fn large(image: &[u8]) -> Option<Vec<u8>> {
    match cover::flaw(image) {
        Some(Flaw::Small | Flaw::Unreadable) => None,
        _ => cover::from_image(image),
    }
}

// ----- EPUB -------------------------------------------------------------

type Both = (Option<Vec<u8>>, Option<Vec<u8>>);

fn of_epub(data: &[u8]) -> Result<Both, AppError> {
    let mut zip = open_zip(data)?;
    let (folder, package) = open_package(&mut zip).map_err(|_| damaged())?;
    let package = xml::parse(&package).map_err(|_| damaged())?;
    let named = named_by_epub(&mut zip, &folder, &package);
    Ok((named, first_of_epub(&mut zip, &folder, &package)))
}

fn named_by_epub(zip: &mut Zip, folder: &str, package: &Document) -> Option<Vec<u8>> {
    let mut left = MAX_READ;
    let mut named = package
        .descendants()
        .filter(|n| is(n, "meta") && n.attribute("name") == Some("cover"));
    let named = named.next_back().and_then(|n| n.attribute("content"));
    let addresses = metadata::cover_addresses(package, named).into_iter();
    for address in addresses.chain(metadata::cover_of_guide(package)) {
        let path = resolve(folder, address);
        let Ok(content) = zip_entry_within(zip, &path, &mut left) else {
            continue;
        };
        let image = match images::kind(&content) {
            Some(_) => Some(content),
            None => only_image(&path, &content, true)
                .and_then(|image| zip_entry_within(zip, &image, &mut left).ok()),
        };
        if let Some(cover) = image.and_then(|image| cover::from_image(&image)) {
            return Some(cover);
        }
    }
    None
}

/// The first image that someone who reads the book sees.
fn first_of_epub(zip: &mut Zip, folder: &str, package: &Document) -> Option<Vec<u8>> {
    let mut left = MAX_READ;
    let mut tried = HashSet::new();
    let items = hrefs(package);
    let order = package.descendants().filter(|n| is(n, "itemref"));
    let pages = order.filter_map(|n| items.get(n.attribute("idref")?).copied());
    for page in pages.take(MAX_CHAPTERS) {
        let path = resolve(folder, page);
        let Ok(content) = zip_entry_within(zip, &path, &mut left) else {
            continue;
        };
        if images::kind(&content).is_some() {
            if let Some(image) = large(&content) {
                return Some(image);
            }
            continue;
        }
        let (html, _, _) = encoding_rs::UTF_8.decode(&content);
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        for image in attribute_values(&html, &[("img", "src"), ("image", "href")]) {
            if image.len() > MAX_HREF_BYTES {
                continue;
            }
            let image = resolve(folder, &image);
            if tried.contains(&image) {
                continue;
            }
            if tried.len() == MAX_TRIES {
                return None;
            }
            let content = zip_entry_within(zip, &image, &mut left).ok();
            if let Some(image) = content.and_then(|content| large(&content)) {
                return Some(image);
            }
            tried.insert(image);
        }
    }
    None
}

/// Whatever its namespace, as for the rest of the package.
fn is(node: &Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

// ----- Comics -----------------------------------------------------------

fn of_comic(data: Bytes) -> Result<Both, AppError> {
    let comic = Comic::open(data)?;
    let page = |number| {
        let (_, image) = comic.page(number).ok()?;
        cover::from_image(&image)
    };
    let named = comic.info().and_then(|xml| front_cover(&xml));
    Ok((named.and_then(page), page(0)))
}

/// The page that `ComicInfo.xml` gives as the cover, from 0.
fn front_cover(xml: &[u8]) -> Option<usize> {
    let (xml, _, _) = encoding_rs::UTF_8.decode(xml);
    let document = xml::parse(&xml).ok()?;
    let mut pages = document.descendants().filter(|n| is(n, "Page"));
    let is_cover = |kinds: &str| kinds.split_whitespace().any(|kind| kind == "FrontCover");
    let page = pages.find(|n| n.attribute("Type").is_some_and(is_cover))?;
    page.attribute("Image")?.parse().ok()
}

// ----- PDF --------------------------------------------------------------

/// A PDF does not name its cover: it is nearly always its first page.
async fn of_pdf(file: &Content) -> Result<Found, AppError> {
    let mut found = Found::default();
    let page = metadata::first_page(file).await?;
    let page = blocking(move || Ok(cover::from_image(&page))).await?;
    found.add(&[Place::FirstPage], page);

    let list = told("pdfimages", &["-list", "-"], file, MAX_LIST).await?;
    let list = String::from_utf8_lossy(&list).into_owned();
    let Some(image) = first_listed(&list) else {
        return Ok(found);
    };
    if image.page == 1 {
        let size = told("pdfinfo", &["-f", "1", "-l", "1", "-"], file, MAX_LIST).await?;
        let size = page_sizes(&String::from_utf8_lossy(&size));
        // That of a scanned page is this page.
        let area = covered(&list).get(&1).copied().unwrap_or_default();
        if size.first().is_some_and(|(x, y)| area > 0.8 * x * y) {
            return Ok(found);
        }
    }
    // From a file made by anyone: it is read apart.
    let image = taken_out(file, &image).await?;
    if !image.is_empty() {
        found.add(&[Place::FirstImage], apart::cover(&image).await?);
    }
    Ok(found)
}

/// Where an image is in a PDF.
#[derive(Debug, PartialEq)]
struct Listed {
    page: usize,
    /// Among those of its page, from 0, which are this many.
    number: usize,
    among: usize,
}

/// The first image that is not an ornament, in what `pdfimages -list` says.
fn first_listed(list: &str) -> Option<Listed> {
    let images = list.lines().skip(2).filter_map(|line| {
        let mut cells = line.split_whitespace();
        let page: usize = cells.next()?.parse().ok()?;
        let is_image = cells.nth(1)? == "image";
        let (width, height): (u64, u64) =
            (cells.next()?.parse().ok()?, cells.next()?.parse().ok()?);
        Some((page, is_image, width, height))
    });
    let images: Vec<_> = images.collect();
    for of_page in images.chunk_by(|a, b| a.0 == b.0) {
        let pixels = of_page.iter().map(|(_, _, x, y)| x.saturating_mul(*y));
        if of_page.len() > MAX_IMAGES || pixels.fold(0, u64::saturating_add) > MAX_PIXELS {
            continue;
        }
        let number = of_page
            .iter()
            .position(|(_, is_image, width, height)| *is_image && cover::is_large(*width, *height));
        if let Some(number) = number {
            return Some(Listed {
                page: of_page[0].0,
                number,
                among: of_page.len(),
            });
        }
    }
    None
}

/// The content of an image, as PNG, or nothing if it cannot be read.
async fn taken_out(file: &Content, image: &Listed) -> Result<Vec<u8>, AppError> {
    // The tool only writes in files. Those that it opens are links, to its output for the
    // image that is wanted: nothing of the document is written on the disk.
    let folder = Links::new(image).map_err(|e| AppError::Internal(e.to_string()))?;
    let (page, root) = (image.page.to_string(), folder.0.join("i"));
    let root = root.to_string_lossy();
    let arguments = ["-q", "-png", "-f", &page, "-l", &page, "-", &root];
    told("pdfimages", &arguments, file, MAX_IMAGE).await
}

/// A folder of links, removed with this.
struct Links(PathBuf);

impl Links {
    fn new(image: &Listed) -> std::io::Result<Self> {
        let name = format!("rayonne-{}", Uuid::new_v4().simple());
        let folder = Self(std::env::temp_dir().join(name));
        DirBuilder::new().mode(0o700).create(&folder.0)?;
        for number in 0..image.among {
            let to = match number == image.number {
                true => "/dev/stdout",
                false => "/dev/null",
            };
            symlink(to, folder.0.join(format!("i-{number:03}.png")))?;
        }
        // With another name, a file is not written.
        std::fs::set_permissions(&folder.0, Permissions::from_mode(0o500))?;
        Ok(folder)
    }
}

impl Drop for Links {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use image::ImageFormat;

    use super::*;
    use crate::test_support::{image, mixed_pdf, zip, Sheet};

    /// As it becomes when it is chosen.
    fn cover_of(image: &[u8]) -> Vec<u8> {
        cover::from_image(image).unwrap()
    }

    fn book(package: &str, files: &[(&str, &[u8])]) -> Content {
        let package = format!("<package xmlns='http://www.idpf.org/2007/opf'>{package}</package>");
        let mut all: Vec<(&str, &[u8])> = vec![
            (
                "META-INF/container.xml",
                b"<container><rootfile full-path='in/p.opf'/></container>",
            ),
            ("in/p.opf", package.as_bytes()),
        ];
        all.extend(files);
        zip(&all).into()
    }

    #[tokio::test]
    async fn epubs_have_a_named_cover_and_a_first_image() {
        let [cover, map, logo] =
            [(300, 400), (320, 400), (40, 40)].map(|(x, y)| image(ImageFormat::Png, x, y));
        let page = "<html><p><img src='../logo.png'/>Text<img src='../map%201.png'/></p></html>";
        let files: [(&str, &[u8]); 5] = [
            ("in/cover.png", &cover),
            ("in/map 1.png", &map),
            ("in/logo.png", &logo),
            ("in/text/a.html", page.as_bytes()),
            ("in/text/c.html", b"<html><img src='../cover.png'/></html>"),
        ];
        let items = "<item id='a' href='text/a.html'/><item id='c' href='text/c.html'/>\
                     <item id='i' href='cover.png'/>";
        let (named, first) = (vec![Place::Named], vec![Place::FirstImage]);
        let both = vec![Place::Named, Place::FirstImage];
        let (cover, map) = (cover_of(&cover), cover_of(&map));
        let meta = "<metadata><meta name='cover' content='i'/></metadata>";
        let guide = "<guide><reference type='cover' href='text/c.html'/></guide>";
        for (meta, spine, guide, expected) in [
            // The logo is an ornament.
            (
                meta,
                "a",
                "",
                vec![(named.clone(), &cover), (first.clone(), &map)],
            ),
            (
                "",
                "a",
                guide,
                vec![(named.clone(), &cover), (first.clone(), &map)],
            ),
            // Nothing is named: it is not said to be.
            ("", "a", "", vec![(first.clone(), &map)]),
            (meta, "c", "", vec![(both, &cover)]),
            (meta, "none", "", vec![(named, &cover)]),
        ] {
            let package = format!(
                "{meta}<manifest>{items}</manifest><spine><itemref idref='{spine}'/></spine>{guide}"
            );
            let found = find("EPUB", &book(&package, &files)).await.unwrap().0;
            let found: Vec<_> = found
                .iter()
                .map(|(places, image)| (places.clone(), image))
                .collect();
            assert!(found == expected, "{package}");
        }
    }

    #[tokio::test]
    async fn an_epub_without_end_is_left() {
        let logo = image(ImageFormat::Png, 40, 40);
        let map = image(ImageFormat::Png, 300, 400);
        let names: Vec<String> = (0..MAX_TRIES).map(|n| format!("in/{n}.png")).collect();
        let shown: String = (0..MAX_TRIES)
            .map(|n| format!("<img src='{n}.png'/>"))
            .collect();
        let page = format!("<html>{shown}<img src='map.png'/></html>");
        let mut files: Vec<(&str, &[u8])> = names.iter().map(|name| (&**name, &*logo)).collect();
        files.push(("in/a.html", page.as_bytes()));
        files.push(("in/map.png", &map));
        let package = "<manifest><item id='a' href='a.html'/></manifest>\
                       <spine><itemref idref='a'/></spine>";
        assert!(find("EPUB", &book(package, &files))
            .await
            .unwrap()
            .0
            .is_empty());
    }

    #[test]
    fn comics_can_name_their_cover() {
        for (xml, expected) in [
            (
                "<ComicInfo><Pages><Page Image='2' Type='FrontCover'/></Pages></ComicInfo>",
                Some(2),
            ),
            (
                "<ComicInfo><Pages><Page Image='1' Type='Deleted FrontCover'/></Pages></ComicInfo>",
                Some(1),
            ),
            (
                "<ComicInfo><Pages><Page Image='1' Type='BackCover'/></Pages></ComicInfo>",
                None,
            ),
            (
                "<ComicInfo><Pages><Page Image='-1' Type='FrontCover'/></Pages></ComicInfo>",
                None,
            ),
            ("<ComicInfo><Title>One</Title></ComicInfo>", None),
            ("not xml", None),
        ] {
            assert_eq!(front_cover(xml.as_bytes()), expected, "{xml}");
        }
    }

    #[test]
    fn ornaments_of_a_pdf_are_not_covers() {
        let list = |lines: &str| {
            format!("page num type width height color comp bpc enc interp object ID x-ppi y-ppi size ratio\n----\n{lines}")
        };
        let logo = "1 0 image 60 60 rgb 3 8 image no 5 0 72 72 1K 1%\n";
        let mask = "3 1 smask 600 800 gray 1 8 image no 6 0 72 72 1K 1%\n";
        let photo = "3 2 image 600 800 rgb 3 8 jpeg no 7 0 72 72 1K 1%\n";
        let at = |page, number, among| {
            Some(Listed {
                page,
                number,
                among,
            })
        };
        assert_eq!(
            first_listed(&list(&format!("{logo}{mask}{photo}"))),
            at(3, 1, 2)
        );
        assert_eq!(first_listed(&list(logo)), None);
        assert_eq!(first_listed(""), None);
        let huge = "2 0 image 60000 60000 rgb 3 8 image no 5 0 72 72 1K 1%\n";
        assert_eq!(first_listed(&list(&format!("{huge}{photo}"))), at(3, 0, 1));
        assert_eq!(first_listed(&list(&photo.repeat(MAX_IMAGES + 1))), None);
    }

    #[tokio::test]
    async fn pdfs_have_a_first_page_and_a_first_image() {
        let places = async |sheets: &[Sheet<'_>]| {
            let found = find("PDF", &mixed_pdf(sheets).into()).await.unwrap().0;
            let sizes = found.into_iter().map(|(places, image)| {
                let image = image::load_from_memory(&image).unwrap();
                (places, image.width(), image.height())
            });
            sizes.collect::<Vec<_>>()
        };
        let photo = image(ImageFormat::Png, 300, 400);
        let found = places(&[Sheet::Text("Title"), Sheet::Scan(&photo)]).await;
        let sizes = found.iter().map(|(places, x, y)| (&places[..], *x, *y));
        let sizes: Vec<_> = sizes.collect();
        assert_eq!(sizes[0].0, [Place::FirstPage]);
        assert_eq!(sizes[1..], [(&[Place::FirstImage][..], 300, 400)]);
        // The image is the page.
        assert_eq!(places(&[Sheet::Scan(&photo)]).await.len(), 1);
        assert_eq!(places(&[Sheet::Text("Title")]).await.len(), 1);
        assert!(find("PDF", &b"%PDF-1.4".to_vec().into())
            .await
            .unwrap()
            .0
            .is_empty());
    }

    #[test]
    fn nothing_of_a_document_is_left_on_the_disk() {
        let links = Links::new(&Listed {
            page: 1,
            number: 1,
            among: 3,
        })
        .unwrap();
        let folder = links.0.clone();
        let to = |name: &str| std::fs::read_link(folder.join(name)).unwrap();
        assert_eq!(to("i-000.png").to_str(), Some("/dev/null"));
        assert_eq!(to("i-001.png").to_str(), Some("/dev/stdout"));
        drop(links);
        assert!(!folder.exists());
    }
}
