//! Recognises the text of an image with the models of PP-OCR, without any other program.
//! It copes with pages that are bent or badly printed, but takes several times longer than
//! Tesseract. The server starts itself again for each page (`rayonne read-page`), so that
//! memory, time and priority have limits.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use rten::Model;
use rten_tensor::prelude::*;
use rten_tensor::NdTensor;
use sha2::{Digest, Sha256};

use super::straight::Grey;
use super::tesseract::{Line, Reading, Word};
use crate::poppler::{self, PdfError};

pub const NAME: &str = "pp-ocr";
/// Of the models, and of what is done with them here: pages are read again when it changes.
pub const VERSION: &str = "PP-OCRv6 small, 1";
/// The command that reads one page.
pub const COMMAND: &str = "read-page";
const FOLDER: &str = "/usr/share/rayonne/pp-ocr";

/// Name and SHA-256 of each file. See `docs/search.md`.
const FILES: [(&str, &str); 3] = [
    (
        "det.onnx",
        "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
    ),
    (
        "rec.onnx",
        "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
    ),
    (
        "rec.yml",
        "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
    ),
];

/// The languages of the models among those of Tesseract, less those of Asia, whose words
/// are not cut by spaces.
pub const LANGUAGES: [&str; 46] = [
    "afr", "aze", "bos", "cat", "ces", "cos", "cym", "dan", "deu", "eng", "est", "eus", "fil",
    "fin", "fra", "frm", "gle", "glg", "hat", "hrv", "hun", "ind", "isl", "ita", "lat", "lav",
    "lit", "ltz", "mlt", "msa", "nld", "nor", "oci", "pol", "por", "que", "ron", "slk", "slv",
    "spa", "sqi", "srp_latn", "swa", "swe", "tur", "vie",
];

const TIMEOUT: Duration = Duration::from_secs(1800);
const MAX_OUTPUT: u64 = 16 << 20;
/// Kilobytes and seconds of processor, as for Tesseract. See the measures in `docs/search.md`.
pub(super) const LIMITS: &str = "{ echo 1000 >/proc/self/oom_score_adj; } 2>/dev/null; \
     ulimit -c 0; ulimit -v 4000000 2>/dev/null; ulimit -t 1205; ulimit -S -t 1200; \
     exec nice -n 15 \"$@\"";

/// Longest side of the image in which the lines are looked for.
const SIDE: usize = 1600;
/// Its sides are multiples of this.
const STEP: usize = 32;
/// From the settings that come with the model.
const INK: f32 = 0.2;
const LINE: f32 = 0.45;
const UNCLIP: f32 = 1.4;
/// Height of the image of a line, longest one, and lines read together.
const HEIGHT: usize = 48;
const LONGEST: usize = 3200;
const TOGETHER: usize = 6;
/// Below this, there is no text.
const SURE: f32 = 0.5;

/// Reads pages in a process of its own.
#[derive(Clone, Debug)]
pub struct Paddle {
    folder: PathBuf,
    threads: usize,
}

impl Paddle {
    /// None if it was turned off, or if its models are not there.
    pub fn installed() -> Option<Self> {
        let setting = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
        if setting("RAYONNE_PPOCR").as_deref() == Some("off") {
            return None;
        }
        let folder = setting("RAYONNE_PPOCR_DIR").unwrap_or_else(|| FOLDER.into());
        let threads = setting("RAYONNE_PPOCR_THREADS").and_then(|n| n.parse().ok());
        Self::of(folder.into(), threads.unwrap_or(1))
    }

    fn of(folder: PathBuf, threads: usize) -> Option<Self> {
        if !folder.join(FILES[0].0).exists() {
            return None;
        }
        for (name, expected) in FILES {
            let found = std::fs::read(folder.join(name)).map(|content| {
                let sum = Sha256::digest(content);
                hex::encode(sum) == expected
            });
            if !found.unwrap_or(false) {
                tracing::warn!(name, folder = %folder.display(), "not the expected model of PP-OCR");
                return None;
            }
        }
        let threads = threads.clamp(1, 64);
        Some(Self { folder, threads })
    }

    /// Reads an image in the PNM format.
    pub async fn read(&self, image: &[u8]) -> Result<Reading, PdfError> {
        let lines = if cfg!(test) {
            // The program of the tests is not the server.
            let (folder, image) = (self.folder.clone(), image.to_vec());
            let work = move || read(&folder, &Grey::parse(&image)?);
            let work = tokio::task::spawn_blocking(work).await;
            work.unwrap_or_else(|e| Err(e.into()))
        } else {
            self.ask(image).await?
        };
        lines.map_err(PdfError::File)
    }

    async fn ask(&self, image: &[u8]) -> Result<Result<Reading>, PdfError> {
        let server = crate::apart::program().map_err(|e| PdfError::File(e.into()))?;
        let threads = format!("RTEN_NUM_THREADS={}", self.threads);
        let folder = self.folder.to_string_lossy();
        let arguments = [
            "-c", LIMITS, "sh", "env", &threads, &server, COMMAND, &folder,
        ];
        let output = poppler::run_whole("sh", &arguments, image, MAX_OUTPUT, TIMEOUT).await?;
        Ok(serde_json::from_slice(&output).context("answer of PP-OCR"))
    }
}

/// What `rayonne read-page FOLDER` does: reads an image and writes its words.
pub fn command(folder: &str) -> Result<()> {
    let mut image = Vec::new();
    std::io::stdin().lock().read_to_end(&mut image)?;
    let reading = read(Path::new(folder), &Grey::parse(&image)?)?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &reading)?;
    out.flush()?;
    Ok(())
}

fn read(folder: &Path, page: &Grey) -> Result<Reading> {
    let letters = std::fs::read_to_string(folder.join("rec.yml"))?;
    let letters = characters(&letters)?;
    let boxes = {
        let model = Model::load_file(folder.join("det.onnx"))?;
        find(&model, page)?
    };
    let model = Model::load_file(folder.join("rec.onnx"))?;
    let mut lines = recognise(&model, &letters, page, &boxes)?;
    lines.retain(|line| !line.words.is_empty());
    Ok(Reading {
        width: page.width as u32,
        height: page.height as u32,
        lines: order(lines),
        ..Reading::default()
    })
}

/// The characters that the model knows, from the list in its settings.
fn characters(settings: &str) -> Result<Vec<String>> {
    let list = settings.split_once("character_dict:\n");
    let (_, list) = list.context("settings of PP-OCR")?;
    let items = list.lines().map_while(|line| line.strip_prefix("  - "));
    let mut characters: Vec<String> = items
        .map(|item| match item.strip_prefix('\'') {
            Some(quoted) => quoted.trim_end_matches('\'').replace("''", "'"),
            None => item.to_string(),
        })
        .map(|item| if item.is_empty() { "'".into() } else { item })
        .collect();
    // It adds the space itself.
    characters.push(" ".into());
    Ok(characters)
}

// ----- Finding the lines ------------------------------------------------

/// A line of text, that may lean and bend: its middle, its direction, and its size.
#[derive(Clone, Copy, Debug)]
struct Slant {
    middle: (f32, f32),
    /// Along the text, of length 1.
    along: (f32, f32),
    length: f32,
    height: f32,
    /// How far down the text is from the straight line, for powers of the place along it,
    /// from -1 to 1.
    bend: [f32; 4],
}

impl Slant {
    /// Follows the text on bent paper: the rectangle would have parts of other lines.
    fn follow(&mut self, points: &[(f32, f32)]) {
        const PARTS: usize = 32;
        if self.length < self.height * 3.0 {
            return;
        }
        let mut parts = [(f32::MAX, f32::MIN); PARTS];
        for (x, y) in points {
            let (x, y) = (x - self.middle.0, y - self.middle.1);
            let (u, v) = (
                x * self.along.0 + y * self.along.1,
                y * self.along.0 - x * self.along.1,
            );
            let part = (u / self.length + 0.5) * PARTS as f32;
            let part = &mut parts[(part.max(0.0) as usize).min(PARTS - 1)];
            *part = (part.0.min(v), part.1.max(v));
        }
        let parts: Vec<(f32, f32, f32)> = parts
            .iter()
            .enumerate()
            .filter(|(_, (top, bottom))| top <= bottom)
            .map(|(i, (top, bottom))| {
                let place = (i as f32 + 0.5) / PARTS as f32 * 2.0 - 1.0;
                (place, (top + bottom) / 2.0, bottom - top + 1.0)
            })
            .collect();
        let mut heights: Vec<f32> = parts.iter().map(|part| part.2).collect();
        heights.sort_by(f32::total_cmp);
        let height = heights[heights.len() * 3 / 4];
        let bend = curve(parts.iter().map(|part| (part.0, part.1)));
        // Straight enough, or no single line.
        if height * 1.25 > self.height || parts.len() < PARTS / 2 {
            return;
        }
        (self.bend, self.height) = (bend, height);
    }

    /// Where a point of the text is on the page, from the middle of the line.
    fn place(&self, u: f32, v: f32) -> (f32, f32) {
        let at = (u / self.length * 2.0).clamp(-1.0, 1.0);
        let v = v + self
            .bend
            .iter()
            .rev()
            .fold(0.0, |sum, part| sum * at + part);
        (
            self.middle.0 + u * self.along.0 - v * self.along.1,
            self.middle.1 + u * self.along.1 + v * self.along.0,
        )
    }
}

/// The curve of the third degree that is the nearest to these points.
fn curve(points: impl Iterator<Item = (f32, f32)>) -> [f32; 4] {
    let mut rows = [[0f64; 5]; 4];
    for (x, y) in points {
        let (x, y) = (f64::from(x), f64::from(y));
        for (i, row) in rows.iter_mut().enumerate() {
            for (j, value) in row.iter_mut().enumerate() {
                let right = if j == 4 { y } else { x.powi(j as i32) };
                *value += x.powi(i as i32) * right;
            }
        }
    }
    // The equations of the least squares, one unknown after the other.
    for i in 0..4 {
        if rows[i][i].abs() < 1e-9 {
            return [0.0; 4];
        }
        let chosen = rows[i].map(|value| value / rows[i][i]);
        rows[i] = chosen;
        for (j, row) in rows.iter_mut().enumerate() {
            let times = row[i];
            if j != i {
                for (value, part) in row.iter_mut().zip(chosen) {
                    *value -= times * part;
                }
            }
        }
    }
    rows.map(|row| row[4] as f32)
}

fn find(model: &Model, page: &Grey) -> Result<Vec<Slant>> {
    let longest = page.width.max(page.height) as f32;
    let scale = (SIDE as f32 / longest).min(1.0);
    let size = |length: usize| {
        let steps = (length as f32 * scale / STEP as f32).round() as usize;
        steps.max(1) * STEP
    };
    let (width, height) = (size(page.width), size(page.height));
    let across = page.width as f32 / width as f32;
    let down = page.height as f32 / height as f32;
    let shades = page.resized(width, height);
    let input = NdTensor::from_fn([1, 3, height, width], |[_, channel, y, x]| {
        let (mean, spread) = [(0.485, 0.229), (0.456, 0.224), (0.406, 0.225)][channel];
        (shades[y * width + x] / 255.0 - mean) / spread
    });
    let output = model.run_one(input.view().into(), None)?;
    let output: NdTensor<f32, 4> = output.try_into()?;
    ensure!(
        output.shape() == [1, 1, height, width],
        "answer of the model"
    );
    let output = output.to_vec();

    let mut is_ink: Vec<bool> = output.iter().map(|p| *p > INK).collect();
    let mut found = Vec::new();
    let mut waiting = Vec::new();
    for start in 0..is_ink.len() {
        if !std::mem::take(&mut is_ink[start]) {
            continue;
        }
        waiting.push(start);
        let (mut points, mut sum) = (Vec::new(), 0.0);
        while let Some(at) = waiting.pop() {
            let (x, y) = (at % width, at / width);
            points.push((x as f32, y as f32));
            sum += output[at];
            for y in y.saturating_sub(1)..(y + 2).min(height) {
                for x in x.saturating_sub(1)..(x + 2).min(width) {
                    if std::mem::take(&mut is_ink[y * width + x]) {
                        waiting.push(y * width + x);
                    }
                }
            }
        }
        if sum / (points.len() as f32) < LINE {
            continue;
        }
        let Some(mut line) = narrowest(&mut points) else {
            continue;
        };
        line.follow(&points);
        // The model gives the heart of the lines.
        let more = line.length * line.height * UNCLIP / (2.0 * (line.length + line.height));
        line.length += 2.0 * more;
        line.height += 2.0 * more;
        if line.height < 6.0 {
            continue;
        }
        // Both scales are nearly the same.
        line.middle = ((line.middle.0 + 0.5) * across, (line.middle.1 + 0.5) * down);
        line.length *= across;
        line.height *= down;
        line.bend = line.bend.map(|part| part * down);
        found.push(line);
    }
    Ok(found)
}

/// The rectangle with the smallest area around these points.
fn narrowest(points: &mut [(f32, f32)]) -> Option<Slant> {
    points.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    // The points that go around the others.
    let mut around: Vec<(f32, f32)> = Vec::new();
    let halves: [&mut dyn Iterator<Item = &(f32, f32)>; 2] =
        [&mut points.iter(), &mut points.iter().rev()];
    for half in halves {
        let first = around.len();
        for point in half {
            while let [.., a, b] = around[first..] {
                let turn = (b.0 - a.0) * (point.1 - a.1) - (b.1 - a.1) * (point.0 - a.0);
                if turn > 0.0 {
                    break;
                }
                around.pop();
            }
            around.push(*point);
        }
        around.pop();
    }
    let mut best: Option<(f32, Slant)> = None;
    for (i, a) in around.iter().enumerate() {
        let b = around[(i + 1) % around.len()];
        let (x, y) = (b.0 - a.0, b.1 - a.1);
        let length = x.hypot(y);
        if length == 0.0 {
            continue;
        }
        let along = (x / length, y / length);
        let bounds = |direction: (f32, f32)| {
            let places = around.iter().map(|p| p.0 * direction.0 + p.1 * direction.1);
            places.fold((f32::MAX, f32::MIN), |(low, high), p| {
                (low.min(p), high.max(p))
            })
        };
        let across = (-along.1, along.0);
        let ((left, right), (top, bottom)) = (bounds(along), bounds(across));
        let (length, height) = (right - left + 1.0, bottom - top + 1.0);
        if best.is_some_and(|(area, _)| area <= length * height) {
            continue;
        }
        let (u, v) = ((left + right) / 2.0, (top + bottom) / 2.0);
        let middle = (u * along.0 + v * across.0, u * along.1 + v * across.1);
        // The text goes to the right, rather than up or down.
        let is_level = along.0.abs() >= along.1.abs();
        let (along, length, height) = match is_level {
            true => (along, length, height),
            false => (across, height, length),
        };
        let along = if along.0 < 0.0 {
            (-along.0, -along.1)
        } else {
            along
        };
        best = Some((
            length * height,
            Slant {
                middle,
                along,
                length,
                height,
                bend: [0.0; 4],
            },
        ));
    }
    best.map(|(_, line)| line)
}

impl Grey {
    fn resized(&self, width: usize, height: usize) -> Vec<f32> {
        let across = self.width as f32 / width as f32;
        let down = self.height as f32 / height as f32;
        // As many points in each pixel as needed not to miss thin strokes.
        let points = (across.max(down).ceil() as usize).max(1);
        let mut shades = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for i in 0..points {
                    for j in 0..points {
                        let part = |n: usize| (n as f32 + 0.5) / points as f32;
                        let x = ((x as f32 + part(j)) * across - 0.5).max(0.0);
                        let y = ((y as f32 + part(i)) * down - 0.5).max(0.0);
                        sum += self.at(
                            x.min((self.width - 1) as f32),
                            y.min((self.height - 1) as f32),
                        );
                    }
                }
                shades.push(sum / (points * points) as f32);
            }
        }
        shades
    }
}

// ----- Reading them -----------------------------------------------------

/// A line that was read, and the rectangle around it.
#[derive(Debug, Default)]
struct Found {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    words: Vec<Word>,
}

fn recognise(
    model: &Model,
    characters: &[String],
    page: &Grey,
    lines: &[Slant],
) -> Result<Vec<Found>> {
    let width = |line: &Slant| {
        let width = line.length / line.height * HEIGHT as f32;
        (width.ceil() as usize).clamp(HEIGHT, LONGEST)
    };
    let mut lines: Vec<&Slant> = lines.iter().collect();
    // Those of the same length together: the others are filled up.
    lines.sort_by_key(|line| width(line));
    let mut found = Vec::new();
    for lines in lines.chunks(TOGETHER) {
        let widest = lines.iter().map(|line| width(line)).max().unwrap_or(HEIGHT);
        let mut input = NdTensor::zeros([lines.len(), 3, HEIGHT, widest]);
        for (i, line) in lines.iter().enumerate() {
            let width = width(line);
            let (across, down) = (line.length / width as f32, line.height / HEIGHT as f32);
            let points = (across.max(down).ceil() as usize).max(1);
            for y in 0..HEIGHT {
                for x in 0..width {
                    let mut sum = 0.0;
                    for part in 0..points {
                        let part = (part as f32 + 0.5) / points as f32;
                        let u = (x as f32 + part) * across - line.length / 2.0;
                        let v = (y as f32 + part) * down - line.height / 2.0;
                        let (x, y) = line.place(u, v);
                        sum += page.at(x - 0.5, y - 0.5);
                    }
                    let shade = sum / points as f32 / 127.5 - 1.0;
                    for channel in 0..3 {
                        input[[i, channel, y, x]] = shade;
                    }
                }
            }
        }
        let output = model.run_one(input.view().into(), None)?;
        let output: NdTensor<f32, 3> = output.try_into()?;
        let [_, steps, classes] = output.shape();
        // The first one is for no character.
        ensure!(classes == characters.len() + 1, "characters of the model");
        for (i, line) in lines.iter().enumerate() {
            let mut letters = Vec::new();
            let mut last = 0;
            for step in 0..steps {
                let (mut class, mut sure) = (0, 0.0);
                for other in 0..classes {
                    let value = output[[i, step, other]];
                    if value > sure {
                        (class, sure) = (other, value);
                    }
                }
                if class != 0 && class != last {
                    let place = (step as f32 + 0.5) / steps as f32 * widest as f32;
                    let place = place / width(line) as f32;
                    letters.push((characters[class - 1].as_str(), sure, place.min(1.0)));
                }
                last = class;
            }
            found.push(line.words(&letters));
        }
    }
    Ok(found)
}

impl Slant {
    /// Cuts the characters of a line, with their place along it from 0 to 1, into words.
    fn words(&self, letters: &[(&str, f32, f32)]) -> Found {
        let sure = letters.iter().map(|letter| letter.1).sum::<f32>();
        let mut found = Found {
            left: f32::MAX,
            top: f32::MAX,
            right: f32::MIN,
            bottom: f32::MIN,
            words: Vec::new(),
        };
        if sure < SURE * letters.len() as f32 {
            return found;
        }
        // Half of a letter around the first and the last one.
        let around = 0.5 / letters.len().max(1) as f32;
        for word in letters.split(|letter| letter.0.trim().is_empty()) {
            let (Some(first), Some(last)) = (word.first(), word.last()) else {
                continue;
            };
            let from = ((first.2 - around).max(0.0) - 0.5) * self.length;
            let to = ((last.2 + around).min(1.0) - 0.5) * self.length;
            let half = self.height / 2.0 / (1.0 + UNCLIP / 4.0);
            let corners = [(from, -half), (to, -half), (from, half), (to, half)]
                .map(|(u, v)| self.place(u, v));
            let least =
                |pick: fn(&(f32, f32)) -> f32| corners.iter().map(pick).fold(f32::MAX, f32::min);
            let most =
                |pick: fn(&(f32, f32)) -> f32| corners.iter().map(pick).fold(f32::MIN, f32::max);
            let (left, top) = (least(|p| p.0).max(0.0), least(|p| p.1).max(0.0));
            let (right, bottom) = (most(|p| p.0), most(|p| p.1));
            found.left = found.left.min(left);
            found.top = found.top.min(top);
            found.right = found.right.max(right);
            found.bottom = found.bottom.max(bottom);
            let sure = word.iter().map(|letter| letter.1).sum::<f32>() / word.len() as f32;
            found.words.push(Word(
                left as i32,
                top as i32,
                (right - left) as i32,
                (bottom - top) as i32,
                (sure * 100.0).clamp(0.0, 100.0).round() as u8,
                word.iter().map(|letter| letter.0).collect(),
            ));
        }
        found
    }
}

// ----- Their order ------------------------------------------------------

/// Puts the lines in the order of reading: one column after the other.
fn order(lines: Vec<Found>) -> Vec<Line> {
    let mut heights: Vec<f32> = lines.iter().map(|line| line.bottom - line.top).collect();
    heights.sort_by(f32::total_cmp);
    let usual = heights.get(heights.len() / 2).copied().unwrap_or_default();
    let mut blocks = Vec::new();
    cut(lines, usual, &mut blocks);
    let mut ordered = Vec::new();
    let mut paragraph = 0;
    for block in blocks {
        let mut last: Option<f32> = None;
        paragraph += 1;
        for row in rows(block) {
            let middle = row.iter().map(|l| l.top + l.bottom).sum::<f32>() / 2.0 / row.len() as f32;
            if last.is_some_and(|last| middle - last > usual * 2.2) {
                paragraph += 1;
            }
            last = Some(middle);
            let words = row.into_iter().flat_map(|line| line.words).collect();
            ordered.push(Line(paragraph, words));
        }
    }
    ordered
}

/// Lines side by side are one: it was found in pieces.
fn rows(mut block: Vec<Found>) -> Vec<Vec<Found>> {
    block.sort_by(|a, b| (a.top + a.bottom).total_cmp(&(b.top + b.bottom)));
    let mut rows: Vec<Vec<Found>> = Vec::new();
    for line in block {
        let is_same = |row: &Vec<Found>| {
            row.iter().all(|other| {
                let shared = line.bottom.min(other.bottom) - line.top.max(other.top);
                let height = (line.bottom - line.top).min(other.bottom - other.top);
                let is_beside =
                    line.left >= other.right - height || other.left >= line.right - height;
                shared > height * 0.5 && is_beside
            })
        };
        match rows.last_mut().filter(|row| is_same(row)) {
            Some(row) => row.push(line),
            None => rows.push(vec![line]),
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.left.total_cmp(&b.left));
    }
    rows
}

/// Cuts a page into blocks, in the order of reading: at the white between two columns, or
/// else above or below what spreads over several of them.
fn cut(lines: Vec<Found>, usual: f32, blocks: &mut Vec<Vec<Found>>) {
    if let Some(at) = gap(&lines, usual) {
        let (left, right) = lines.into_iter().partition(|line| line.left < at);
        cut(left, usual, blocks);
        cut(right, usual, blocks);
        return;
    }
    let mut lines = lines;
    lines.sort_by(|a, b| a.top.total_cmp(&b.top));
    // The largest part that has columns, once what is above or below is left out.
    let mut whole = 0..lines.len();
    let mut columns = None;
    'search: for left_out in 1..lines.len().saturating_sub(5).min(40) {
        for above in 0..=left_out {
            let part = above..lines.len() - (left_out - above);
            let top = lines[part.start].top;
            // Lines are cut between rows, and not through one.
            let before = lines[..part.start]
                .iter()
                .all(|line| line.bottom <= top + usual * 0.5);
            let bottom = lines[part.clone()]
                .iter()
                .map(|l| l.bottom)
                .fold(f32::MIN, f32::max);
            let after = lines[part.end..]
                .iter()
                .all(|line| line.top >= bottom - usual * 0.5);
            if before && after && gap(&lines[part.clone()], usual).is_some() {
                columns = Some(part.clone());
                whole = part;
                break 'search;
            }
        }
    }
    if columns.is_none() {
        blocks.push(lines);
        return;
    }
    let below = lines.split_off(whole.end);
    let middle = lines.split_off(whole.start);
    for part in [lines, middle, below] {
        if !part.is_empty() {
            cut(part, usual, blocks);
        }
    }
}

/// Where a column of white separates at least three lines on each side, that are next to
/// each other.
fn gap(lines: &[Found], usual: f32) -> Option<f32> {
    let mut sides: Vec<(f32, f32)> = lines.iter().map(|line| (line.left, line.right)).collect();
    sides.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut reached = sides.first()?.1;
    for (count, (left, right)) in sides.iter().enumerate() {
        if left - reached > usual * 0.4 && count >= 3 && sides.len() - count >= 3 {
            let bounds = |is_left: bool| {
                let side = lines.iter().filter(|line| (line.left < *left) == is_left);
                side.fold((f32::MAX, f32::MIN), |(top, bottom), line| {
                    (top.min(line.top), bottom.max(line.bottom))
                })
            };
            let (one, other) = (bounds(true), bounds(false));
            let shared = one.1.min(other.1) - one.0.max(other.0);
            if shared > usual * 2.0 {
                return Some(*left);
            }
        }
        reached = reached.max(*right);
    }
    None
}

/// The command line of the server: true if it was for this module.
pub fn run(arguments: &[String]) -> Result<bool> {
    match arguments {
        [name, folder] if name == COMMAND => command(folder).map(|()| true),
        [name, ..] if name == COMMAND => bail!("usage: rayonne {COMMAND} FOLDER < IMAGE"),
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(left: i32, top: i32, width: i32, text: &str) -> Found {
        Found {
            left: left as f32,
            top: top as f32,
            right: (left + width) as f32,
            bottom: (top + 20) as f32,
            words: vec![Word(left, top, width, 20, 90, text.into())],
        }
    }

    #[test]
    fn columns_are_read_one_after_the_other() {
        let mut lines = vec![line(100, 0, 700, "title"), line(100, 400, 700, "foot")];
        for i in (0..5).rev() {
            lines.push(line(500, 60 + i * 30, 300, &format!("right{i}")));
            // Found in two pieces, not cut at the same place in each line.
            let end = 150 + i * 30;
            lines.push(line(110 + end, 62 + i * 30, 290 - end, &format!("b{i}")));
            lines.push(line(100, 60 + i * 30, end, &format!("a{i}")));
        }
        let ordered = order(lines);
        let text = |line: &Line| line.1.iter().map(|word| word.5.clone()).collect::<Vec<_>>();
        let text: Vec<String> = ordered.iter().map(|line| text(line).join(" ")).collect();
        let left = (0..5).map(|i| format!("a{i} b{i}"));
        let right = (0..5).map(|i| format!("right{i}"));
        let mut expected = vec!["title".to_string()];
        expected.extend(left.chain(right));
        expected.push("foot".into());
        assert_eq!(text, expected);
        assert!(order(Vec::new()).is_empty());
    }

    #[test]
    fn a_leaning_line_is_cut_into_words() {
        // A band of 100 by 10 that goes down to the right.
        let along = (0.8, 0.6);
        let points = (0..=100).flat_map(|u| (0..=10).map(move |v| (u as f32, v as f32)));
        let turn = |(u, v): (f32, f32)| (u * along.0 - v * along.1, u * along.1 + v * along.0);
        let mut points: Vec<_> = points.map(turn).collect();
        let slant = narrowest(&mut points).unwrap();
        assert!((slant.length - 101.0).abs() < 0.1 && (slant.height - 11.0).abs() < 0.1);
        assert!((slant.along.0 - 0.8).abs() < 0.01 && (slant.along.1 - 0.6).abs() < 0.01);

        let letters = [
            ("l", 1.0, 0.1),
            ("a", 0.8, 0.2),
            (" ", 1.0, 0.5),
            ("é", 1.0, 0.9),
        ];
        let found = slant.words(&letters);
        let words: Vec<_> = found
            .words
            .iter()
            .map(|word| (word.5.as_str(), word.4))
            .collect();
        assert_eq!(words, [("la", 90), ("é", 100)]);
        assert!(found.words[0].0 < found.words[1].0 && found.words[0].1 < found.words[1].1);
        // A stain is no text.
        assert!(slant.words(&[("x", 0.3, 0.5)]).words.is_empty());
    }

    #[test]
    fn a_bent_line_is_followed() {
        let bend = |x: f32| 30.0 * (x / 300.0 - 0.5).powi(2) * 4.0 + 100.0;
        let points = (0..=300).flat_map(|x| (-5..=5).map(move |v| (x as f32, v as f32)));
        let mut points: Vec<_> = points.map(|(x, v)| (x, bend(x) + v)).collect();
        let mut line = narrowest(&mut points).unwrap();
        assert!(line.height > 35.0);
        line.follow(&points);
        assert!(line.height < 18.0, "{}", line.height);
        for u in [-140.0, -70.0, 0.0, 70.0, 140.0] {
            let (x, y) = line.place(u, 0.0);
            assert!((y - bend(x)).abs() < 1.5, "{x} {y} {}", bend(x));
        }
        // A block that is no line stays whole.
        let mut points: Vec<_> = (0..5000)
            .map(|i| ((i % 100) as f32, (i / 100) as f32))
            .collect();
        let mut block = narrowest(&mut points).unwrap();
        block.follow(&points);
        assert_eq!(block.bend, [0.0; 4]);
    }

    #[test]
    fn the_letters_of_the_model_are_known() {
        let settings =
            "PostProcess:\n  character_dict:\n  - a\n  - ''''\n  - '-'\n  - é\nother: 1\n";
        assert_eq!(characters(settings).unwrap(), ["a", "'", "-", "é", " "]);
        assert!(characters("other: 1").is_err());
        assert!(run(&["serve".into()]).is_ok_and(|done| !done));
        assert!(run(&[COMMAND.into()]).is_err());
    }

    #[test]
    fn other_models_are_not_used() {
        let folder = std::env::temp_dir().join(format!("rayonne-models-{}", uuid::Uuid::new_v4()));
        assert!(Paddle::of(folder.clone(), 1).is_none());
        std::fs::create_dir(&folder).unwrap();
        for (name, _) in FILES {
            std::fs::write(folder.join(name), "something else").unwrap();
        }
        let paddle = Paddle::of(folder.clone(), 1);
        std::fs::remove_dir_all(folder).unwrap();
        assert!(paddle.is_none());
    }
}
