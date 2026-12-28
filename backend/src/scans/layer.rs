//! Adds recognised words, invisible, to pages of a PDF, where they are on the scans. This
//! describes the change in the JSON of `qpdf` (https://qpdf.readthedocs.io/en/12.2/json.html),
//! which then writes the file: only these pages get something more, before what they show.

use std::collections::HashMap;
use std::fmt::Write;

use anyhow::{ensure, Context, Result};
use base64::prelude::{Engine as _, BASE64_STANDARD};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::{json, Map, Value};

use super::tesseract::{Line, Reading, Word};

/// A font without any drawing, from Tesseract (Apache License 2.0).
const FONT: &[u8] = include_bytes!("../../assets/invisible.ttf");
/// Its name in the resources of the pages.
const NAME: &str = "/RayonneText";
/// Width of each character, in thousandths of the size of the font. Programs want an integer.
const ADVANCE: u32 = 500;

/// The place of a page, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page {
    /// What the image that was read shows: `[left, bottom, right, top]`.
    pub media: [f64; 4],
    /// Quarter turns to the right when it is shown.
    pub turns: u8,
}

impl Page {
    /// From what `pdfinfo -box` says of each page.
    pub fn all(info: &str) -> Vec<Self> {
        let mut pages: Vec<Self> = Vec::new();
        for line in info.lines() {
            let mut words = line.split_whitespace();
            let (Some("Page"), Some(Ok(number)), Some(what)) = (
                words.next(),
                words.next().map(str::parse::<usize>),
                words.next(),
            ) else {
                continue;
            };
            if number == pages.len() + 1 && what == "size:" {
                pages.push(Self {
                    media: [0.0, 0.0, 1.0, 1.0],
                    turns: 0,
                });
                continue;
            }
            let Some(page) = number.checked_sub(1).and_then(|i| pages.get_mut(i)) else {
                continue;
            };
            let numbers: Vec<f64> = words.filter_map(|word| word.parse().ok()).collect();
            match (what, <[f64; 4]>::try_from(&numbers[..])) {
                ("MediaBox:", Ok(sides)) => page.media = sides,
                ("rot:", _) => {
                    let degrees = numbers.first().copied().unwrap_or_default();
                    page.turns = (degrees / 90.0).rem_euclid(4.0) as u8;
                }
                _ => {}
            }
        }
        pages
    }

    /// Width and height as shown.
    fn size(&self) -> (f64, f64) {
        let [left, bottom, right, top] = self.media;
        let (width, height) = ((right - left).max(1.0), (top - bottom).max(1.0));
        match self.turns % 2 {
            0 => (width, height),
            _ => (height, width),
        }
    }

    /// From the page as shown, with its origin at the bottom left, to that of the file.
    fn matrix(&self) -> String {
        let [left, bottom, right, top] = self.media;
        match self.turns {
            0 => format!("1 0 0 1 {left} {bottom}"),
            1 => format!("0 1 -1 0 {right} {bottom}"),
            2 => format!("-1 0 0 -1 {right} {top}"),
            _ => format!("0 -1 1 0 {left} {top}"),
        }
    }
}

/// The bottom and the height of a line at one of its words. Letters such as `a` and `g` do
/// not reach the same heights: the words next to each other tell.
fn reach(near: &[Word], word: &Word) -> (i32, i32) {
    let highest = near.iter().map(|w| w.1).min().unwrap_or(word.1);
    let lowest = near.iter().map(|w| w.1 + w.3).max().unwrap_or(word.1);
    let usual = near.iter().map(|w| w.3).max().unwrap_or(word.3);
    match lowest - highest <= usual * 3 / 2 {
        true => (lowest, lowest - highest),
        // One of them is on another line, or the line is bent.
        false => (word.1 + word.3, word.3),
    }
}

/// The words of one page.
fn content(page: &Page, reading: &Reading) -> String {
    let (width, height) = page.size();
    let across = width / f64::from(reading.width.max(1));
    let down = height / f64::from(reading.height.max(1));
    // The image was turned around its middle before it was read.
    let (sin, cos) = f64::from(reading.angle).to_radians().sin_cos();
    let middle = (
        f64::from(reading.width) / 2.0,
        f64::from(reading.height) / 2.0,
    );
    let mut out = format!("q {} cm BT 3 Tr {NAME} 1 Tf\n", page.matrix());
    // Lines of the same text seldom have the same letters, so nor the same height. Programs
    // take text of the same size for one paragraph, which they copy in order.
    let mut heights: Vec<i32> = Vec::new();
    for Line(_, words) in &reading.lines {
        heights.extend(words.iter().map(|word| reach(words, word).1));
    }
    heights.sort_unstable();
    let usual = heights.get(heights.len() / 2).copied().unwrap_or(0);
    for Line(_, words) in &reading.lines {
        for (i, word) in words.iter().enumerate() {
            let near = &words[i.saturating_sub(2)..(i + 3).min(words.len())];
            // The whole line, or the words next to this one when the paper is bent.
            let whole = reach(words, word);
            let (lowest, height_read) = match whole == (word.1 + word.3, word.3) {
                true => reach(near, word),
                false => whole,
            };
            let size = match height_read * 3 > usual * 2 && height_read * 2 < usual * 3 {
                true => usual,
                false => height_read,
            };
            let codes: String = word
                .5
                .encode_utf16()
                .fold(String::new(), |mut codes, unit| {
                    write!(codes, "{unit:04X}").ok();
                    codes
                });
            let count = word.5.encode_utf16().count() as f64;
            if count == 0.0 || word.2 <= 0 || size <= 0 {
                continue;
            }
            let (x, y) = (f64::from(word.0) - middle.0, f64::from(lowest) - middle.1);
            let (x, y) = (middle.0 + x * cos - y * sin, middle.1 + x * sin + y * cos);
            let (x, y) = (x * across, height - y * down);
            let size = f64::from(size) * down;
            let stretch = f64::from(word.2) * across / (count * f64::from(ADVANCE) / 1000.0 * size);
            // With a space, for programs that copy what is selected.
            let space = if i + 1 < words.len() { "0020" } else { "" };
            writeln!(
                out,
                "{:.4} {:.4} {:.4} {:.4} {x:.2} {y:.2} Tm <{codes}{space}> Tj",
                size * stretch * cos,
                -size * stretch * sin,
                size * sin,
                size * cos,
            )
            .ok();
        }
    }
    out.push_str("ET Q\n");
    out
}

/// The change to a file, from what `qpdf --json=2 --json-key=pages --json-key=qpdf` says of
/// it, that gives these words to its pages, counted from 1. None if it would be too large.
pub fn change(file: &Value, words: &[(usize, Page, Reading)]) -> Result<Option<Value>> {
    let (header, objects) = (&file["qpdf"][0], &file["qpdf"][1]);
    let objects = objects.as_object().context("objects of the file")?;
    let last = header["maxobjectid"].as_i64().context("last object")?;
    let mut new = New {
        last,
        objects: Map::new(),
    };
    let font = new.font();
    let mut copied = 0;
    // A page can be there several times.
    let mut done: HashMap<&str, usize> = HashMap::new();
    for (number, page, reading) in words {
        let reference = file["pages"][number - 1]["object"].as_str();
        let reference = reference.context("a page is missing")?;
        if done.insert(reference, *number).is_some() {
            continue;
        }
        let key = format!("obj:{reference}");
        let mut value = objects
            .get(&key)
            .map_or(Value::Null, |o| o["value"].clone());
        ensure!(value.is_object(), "a page is not described");
        let content = new.stream(json!({}), content(page, reading).as_bytes());
        // Before the rest: it changes nothing to what comes after, and is not changed by it.
        let mut contents = vec![json!(content)];
        match resolve(objects, &value["/Contents"]) {
            Value::Array(parts) => contents.extend(parts.iter().cloned()),
            Value::Null => contents.extend(
                // A stream has no value.
                Some(&value["/Contents"]).filter(|v| v.is_string()).cloned(),
            ),
            _ => ensure!(false, "contents of a page"),
        }
        let mut resources = inherited(objects, &value, "/Resources");
        // Many pages can share what is copied for each of them.
        copied +=
            size_of_all(&resources) + size_of(&value) + contents.iter().map(size_of).sum::<usize>();
        if copied > MAX_COPIED_BYTES {
            return Ok(None);
        }
        let mut fonts = match resolve(objects, resources.get("/Font").unwrap_or(&Value::Null)) {
            Value::Object(fonts) => {
                copied += size_of_all(fonts);
                fonts.clone()
            }
            _ => Map::new(),
        };
        fonts.insert(NAME.into(), json!(font));
        resources.insert("/Font".into(), Value::Object(fonts));
        value["/Contents"] = Value::Array(contents);
        value["/Resources"] = Value::Object(resources);
        new.objects.insert(key, json!({ "value": value }));
    }
    // Without it, as in a file that had to be repaired, some programs complain.
    let trailer = objects.get("trailer").map(|trailer| &trailer["value"]);
    if let Some(trailer) = trailer.filter(|t| t.is_object() && t["/Size"].is_null()) {
        let mut trailer = trailer.clone();
        trailer["/Size"] = json!(new.last + 1);
        new.objects
            .insert("trailer".into(), json!({ "value": trailer }));
    }
    let mut header = header.clone();
    header["maxobjectid"] = json!(new.last);
    Ok(Some(json!({ "qpdf": [header, new.objects] })))
}

const MAX_COPIED_BYTES: usize = 128 << 20;

/// About how much memory a value takes.
fn size_of(value: &Value) -> usize {
    32 + match value {
        Value::String(text) => text.len(),
        Value::Array(values) => values.iter().map(size_of).sum(),
        Value::Object(values) => size_of_all(values),
        _ => 0,
    }
}

fn size_of_all(values: &Map<String, Value>) -> usize {
    let sizes = values
        .iter()
        .map(|(key, value)| 64 + key.len() + size_of(value));
    sizes.sum()
}

/// What a value is, or the object that it names. Null for a stream.
fn resolve<'a>(objects: &'a Map<String, Value>, value: &'a Value) -> &'a Value {
    let object = |name: &str| objects.get(&format!("obj:{name}"));
    match value.as_str() {
        Some(name) if name.ends_with(" R") => {
            object(name).map_or(&Value::Null, |object| &object["value"])
        }
        _ => value,
    }
}

/// A dictionary that a page has, or gets from the groups of pages where it is.
fn inherited(objects: &Map<String, Value>, page: &Value, key: &str) -> Map<String, Value> {
    let mut node = page;
    // More levels would be a loop.
    for _ in 0..64 {
        if let Value::Object(found) = resolve(objects, &node[key]) {
            return found.clone();
        }
        node = resolve(objects, &node["/Parent"]);
    }
    Map::new()
}

/// The objects to add.
struct New {
    last: i64,
    objects: Map<String, Value>,
}

impl New {
    fn add(&mut self, object: Value) -> String {
        self.last += 1;
        let reference = format!("{} 0 R", self.last);
        self.objects.insert(format!("obj:{reference}"), object);
        reference
    }

    fn stream(&mut self, mut dict: Value, content: &[u8]) -> String {
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::default());
        // Writing in memory does not fail.
        std::io::Write::write_all(&mut packed, content).ok();
        let packed = packed.finish().unwrap_or_default();
        dict["/Filter"] = json!("/FlateDecode");
        self.add(json!({ "stream": { "dict": dict, "data": BASE64_STANDARD.encode(packed) } }))
    }

    /// A font whose codes are those of the characters, so that it has all of them.
    fn font(&mut self) -> String {
        let characters = self.stream(
            json!({}),
            b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
              /CIDSystemInfo <</Registry (Adobe) /Ordering (UCS) /Supplement 0>> def\n\
              /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
              1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
              1 beginbfrange\n<0000> <FFFF> <0000>\nendbfrange\n\
              endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend",
        );
        // Each one is drawn as the only glyph of the font.
        let glyphs = self.stream(json!({}), &[0, 1].repeat(1 << 16));
        let drawings = self.stream(json!({ "/Length1": FONT.len() }), FONT);
        // Poppler takes a descent of 0 for one that is not known.
        let descriptor = self.add(json!({ "value": {
            "/Type": "/FontDescriptor", "/FontName": "/RayonneInvisible", "/Flags": 5,
            "/FontBBox": [0, 0, ADVANCE, 1000], "/ItalicAngle": 0, "/Ascent": 1000,
            "/Descent": -1, "/CapHeight": 1000, "/StemV": 80, "/FontFile2": drawings,
        } }));
        let letters = self.add(json!({ "value": {
            "/Type": "/Font", "/Subtype": "/CIDFontType2", "/BaseFont": "/RayonneInvisible",
            "/DW": ADVANCE, "/CIDToGIDMap": glyphs, "/FontDescriptor": descriptor,
            "/CIDSystemInfo": {
                "/Registry": "u:Adobe", "/Ordering": "u:Identity", "/Supplement": 0,
            },
        } }));
        self.add(json!({ "value": {
            "/Type": "/Font", "/Subtype": "/Type0", "/BaseFont": "/RayonneInvisible",
            "/Encoding": "/Identity-H", "/DescendantFonts": [letters], "/ToUnicode": characters,
        } }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "Pages:           2\n\
        Page    1 size:  500 x 700 pts\nPage    1 rot:   0\n\
        Page    1 MediaBox:    10.00    20.00   610.00   820.00\n\
        Page    1 CropBox:     10.00    20.00   510.00   720.00\n\
        Page    2 size:  700 x 500 pts\nPage    2 rot:   90\n\
        Page    2 MediaBox:    10.00    20.00   610.00   820.00\n";

    #[test]
    fn pages_are_turned_as_they_are_shown() {
        let pages = Page::all(INFO);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].media, [10.0, 20.0, 610.0, 820.0]);
        assert_eq!(
            (pages[0].size(), pages[1].size()),
            ((600.0, 800.0), (800.0, 600.0))
        );
        // Where the bottom left corner of what is shown is in the file.
        for (turns, corner) in [
            (0, "1 0 0 1 10 20"),
            (1, "0 1 -1 0 610 20"),
            (2, "-1 0 0 -1 610 820"),
            (3, "0 -1 1 0 10 820"),
        ] {
            assert_eq!(Page { turns, ..pages[0] }.matrix(), corner);
        }
        assert!(Page::all("Pages: 0\nPage 9 rot: 0\n").is_empty());
    }

    fn reading(angle: f32) -> Reading {
        let word = |left, top, height, text: &str| Word(left, top, 100, height, 90, text.into());
        Reading {
            width: 1200,
            height: 1600,
            angle,
            lines: vec![Line(
                1,
                vec![word(100, 200, 40, "Hé"), word(250, 210, 30, "a")],
            )],
        }
    }

    #[test]
    fn words_are_where_the_image_shows_them() {
        let page = Page::all(INFO)[0];
        let text = content(&page, &reading(0.0));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[1],
            "50.0000 -0.0000 0.0000 20.0000 50.00 680.00 Tm <004800E90020> Tj"
        );
        // As high as the word next to it, and without a space at the end.
        assert_eq!(
            lines[2],
            "100.0000 -0.0000 0.0000 20.0000 125.00 680.00 Tm <0061> Tj"
        );
        // Its lines went down to the right: so does the text.
        let text = content(&page, &reading(90.0));
        assert!(text.contains("0.0000 -50.0000 20.0000 0.0000 "), "{text}");
    }

    #[test]
    fn only_the_pages_that_were_read_change() {
        let file = json!({
            "pages": [{ "object": "3 0 R" }, { "object": "4 0 R" }, { "object": "5 0 R" }],
            "qpdf": [{ "jsonversion": 2, "maxobjectid": 9 }, {
                "obj:2 0 R": { "value": { "/Resources": "7 0 R", "/Kids": [] } },
                "obj:3 0 R": { "value": { "/Parent": "2 0 R", "/Contents": "6 0 R" } },
                "obj:4 0 R": { "value": { "/Parent": "2 0 R", "/Contents": "6 0 R" } },
                "obj:5 0 R": { "value": { "/Contents": "8 0 R", "/Resources": {} } },
                "obj:6 0 R": { "stream": { "dict": {} } },
                "obj:7 0 R": { "value": { "/Font": "9 0 R", "/XObject": { "/I": "1 0 R" } } },
                "obj:8 0 R": { "value": ["6 0 R", "6 0 R"] },
                "obj:9 0 R": { "value": { "/F1": "1 0 R" } },
                "trailer": { "value": { "/Root": "1 0 R" } },
            }],
        });
        let page = Page::all(INFO)[0];
        let words = [(1, page, reading(0.0)), (3, page, reading(0.0))];
        let change = change(&file, &words).unwrap().unwrap();
        let objects = &change["qpdf"][1];
        assert!(objects["obj:4 0 R"].is_null() && objects["obj:6 0 R"].is_null());
        let first = &objects["obj:3 0 R"]["value"];
        assert_eq!(first["/Contents"][1], "6 0 R");
        assert_eq!(first["/Resources"]["/XObject"]["/I"], "1 0 R");
        assert_eq!(first["/Resources"]["/Font"]["/F1"], "1 0 R");
        let font = first["/Resources"]["/Font"][NAME].as_str().unwrap();
        assert_eq!(
            objects[format!("obj:{font}")]["value"]["/Subtype"],
            "/Type0"
        );
        assert_eq!(
            objects["obj:5 0 R"]["value"]["/Contents"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let last = change["qpdf"][0]["maxobjectid"].as_i64().unwrap();
        assert_eq!(objects["trailer"]["value"]["/Size"], last + 1);
        assert!(super::change(&file, &[(4, page, reading(0.0))]).is_err());

        // What the pages share would be copied for each one.
        let mut shared = file.clone();
        let many: Map<String, Value> = (0..100_000).map(|i| (format!("/{i}"), json!(i))).collect();
        shared["pages"] = json!(vec![Value::Null; 20]);
        let mut words = Vec::new();
        for i in 1..=20 {
            let name = format!("{} 0 R", 1000 + i);
            shared["pages"][i - 1] = json!({ "object": name });
            shared["qpdf"][1][format!("obj:{name}")] =
                json!({ "value": { "/Resources": "2000 0 R" } });
            words.push((i, page, reading(0.0)));
        }
        shared["qpdf"][1]["obj:2000 0 R"] = json!({ "value": many });
        assert!(super::change(&shared, &words[..1]).unwrap().is_some());
        assert!(super::change(&shared, &words).unwrap().is_none());
    }
}
