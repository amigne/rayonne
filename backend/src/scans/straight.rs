//! Makes the image of a page easier to read: evens out its light and turns it straight.
//! Then tells whether what was read of it can be trusted.

use anyhow::{ensure, Context, Result};

use super::tesseract::Reading;

/// Turned by less than this, in degrees, a page is read as well.
const STRAIGHT: f32 = 0.3;
const STEEPEST: f32 = 10.0;
/// When the two halves of a page lean this much differently, its paper is bent.
const BENT: f32 = 1.5;
/// Sides of the small images in which the angle and the letters are looked for.
const SMALL: usize = 1000;
const MEDIUM: usize = 1600;
/// A page is read with difficulty below this confidence.
pub const HESITANT: f32 = 85.0;
/// Darker than this once the light is even, it is ink.
const INK: u8 = 150;

/// An image in shades of grey.
#[derive(Clone)]
pub struct Grey {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

impl Grey {
    /// Reads what `pdftoppm -gray` writes.
    pub fn parse(image: &[u8]) -> Result<Self> {
        let mut at = 0;
        let mut word = || {
            while image.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            let start = at;
            while image.get(at).is_some_and(|c| !c.is_ascii_whitespace()) {
                at += 1;
            }
            std::str::from_utf8(&image[start..at]).unwrap_or_default()
        };
        ensure!(word() == "P5", "not a grey image");
        let (width, height) = (word().parse()?, word().parse()?);
        ensure!(word() == "255", "not 256 shades");
        let pixels = image.get(at + 1..).unwrap_or_default();
        let size = usize::checked_mul(width, height).context("size of the image")?;
        ensure!(size > 0 && pixels.len() >= size, "the image is cut");
        Ok(Self {
            width,
            height,
            pixels: pixels[..size].to_vec(),
        })
    }

    pub fn to_pnm(&self) -> Vec<u8> {
        let mut out = format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.pixels);
        out
    }

    /// The same image with its longest side at most this long.
    fn shrink(&self, side: usize) -> Self {
        let longest = self.width.max(self.height);
        if longest <= side {
            return self.clone();
        }
        let size = |length: usize| (length * side / longest).max(1);
        let (width, height) = (size(self.width), size(self.height));
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            let rows = y * self.height / height..(y + 1) * self.height / height;
            for x in 0..width {
                let columns = x * self.width / width..(x + 1) * self.width / width;
                let sum: usize = rows
                    .clone()
                    .flat_map(|row| &self.pixels[row * self.width..][columns.clone()])
                    .map(|shade| usize::from(*shade))
                    .sum();
                pixels.push((sum / (rows.len() * columns.len()).max(1)) as u8);
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// The shade at a place between pixels, or that of the paper outside.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (left, top) = (x.floor(), y.floor());
        let (across, down) = (x - left, y - top);
        let shade = |x: f32, y: f32| {
            let is_inside = x >= 0.0 && y >= 0.0 && x < self.width as f32 && y < self.height as f32;
            match is_inside {
                true => f32::from(self.pixels[y as usize * self.width + x as usize]),
                false => 255.0,
            }
        };
        let above = shade(left, top) * (1.0 - across) + shade(left + 1.0, top) * across;
        let below = shade(left, top + 1.0) * (1.0 - across) + shade(left + 1.0, top + 1.0) * across;
        above * (1.0 - down) + below * down
    }

    /// The shade of the paper around each pixel of a small copy.
    fn paper(&self) -> Self {
        let mut small = self.shrink(MEDIUM / 2);
        // Letters are thinner than this.
        small.spread(4, |near| near.iter().copied().max().unwrap_or(255));
        for _ in 0..2 {
            small.spread(12, |near| {
                let sum: usize = near.iter().map(|shade| usize::from(*shade)).sum();
                (sum / near.len()) as u8
            });
        }
        small
    }

    /// Replaces each pixel by what its neighbours in its row, then in its column, give.
    fn spread(&mut self, around: usize, give: impl Fn(&[u8]) -> u8) {
        for (count, length, step, next) in [
            (self.height, self.width, 1, self.width),
            (self.width, self.height, self.width, 1),
        ] {
            let mut line = vec![0; length];
            for start in (0..count).map(|i| i * next) {
                for (i, shade) in line.iter_mut().enumerate() {
                    *shade = self.pixels[start + i * step];
                }
                for i in 0..length {
                    let near = &line[i.saturating_sub(around)..(i + around + 1).min(length)];
                    self.pixels[start + i * step] = give(near);
                }
            }
        }
    }

    /// The same page as if its paper were white everywhere.
    fn lit(&self, paper: &Self) -> Self {
        let across = paper.width as f32 / self.width as f32;
        let down = paper.height as f32 / self.height as f32;
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for (y, row) in self.pixels.chunks_exact(self.width).enumerate() {
            let y = ((y as f32 + 0.5) * down - 0.5).clamp(0.0, (paper.height - 1) as f32);
            for (x, shade) in row.iter().enumerate() {
                let x = ((x as f32 + 0.5) * across - 0.5).clamp(0.0, (paper.width - 1) as f32);
                // A dark picture stays dark.
                let paper = paper.at(x, y).max(60.0);
                pixels.push((f32::from(*shade) * 255.0 / paper).min(255.0) as u8);
            }
        }
        Self { pixels, ..*self }
    }

    fn turned(&self, degrees: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (middle, half) = (self.width as f32 / 2.0, self.height as f32 / 2.0);
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for y in 0..self.height {
            let y = y as f32 - half;
            for x in 0..self.width {
                let x = x as f32 - middle;
                let shade = self.at(middle + x * cos - y * sin, half + x * sin + y * cos);
                pixels.push(shade as u8);
            }
        }
        Self { pixels, ..*self }
    }

    /// How much the lines lean, in degrees, down to the right.
    fn angle(&self) -> f32 {
        let ink: Vec<(f32, f32)> = self
            .pixels
            .iter()
            .enumerate()
            .filter(|(_, shade)| **shade < INK)
            .map(|(i, _)| ((i % self.width) as f32, (i / self.width) as f32))
            .collect();
        let middle = self.width as f32 / 2.0;
        let (left, right): (Vec<_>, Vec<_>) = ink.iter().partition(|(x, _)| *x < middle);
        let Some(whole) = self.lean(&ink) else {
            return 0.0;
        };
        // The lines of bent paper go down on one side and up on the other: straight, on the
        // whole.
        let angle = match (self.lean(&left), self.lean(&right)) {
            (Some(left), Some(right)) if (left - right).abs() > BENT => (left + right) / 2.0,
            _ => whole,
        };
        if angle.abs() >= STRAIGHT {
            angle
        } else {
            0.0
        }
    }

    /// The angle at which rows of letters and the white between them contrast the most.
    /// None if no angle is much better than the others, as in a picture.
    fn lean(&self, ink: &[(f32, f32)]) -> Option<f32> {
        let mut rows = vec![0i64; self.height + self.width];
        let mut contrast = |degrees: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let shift = self.width as f32 / 2.0;
            rows.fill(0);
            for (x, y) in ink {
                let row = y * cos - (x - shift) * sin + shift;
                if let Some(count) = rows.get_mut(row.max(0.0) as usize) {
                    *count += 1;
                }
            }
            let steps = rows.windows(2).map(|pair| (pair[1] - pair[0]).pow(2));
            steps.sum::<i64>()
        };
        // Straight, unless another angle is better.
        let straight = contrast(0.0);
        let (mut best, mut sum) = ((straight, 0.0), 0);
        let steps = (STEEPEST * 2.0) as i32;
        for degrees in (-steps..=steps).map(|i| i as f32 / 2.0) {
            let found = contrast(degrees);
            sum += found;
            if found > best.0 {
                best = (found, degrees);
            }
        }
        let near = best.1;
        for degrees in (-4..=4).map(|i| near + i as f32 / 10.0) {
            let found = contrast(degrees);
            if found > best.0 {
                best = (found, degrees);
            }
        }
        let mean = sum / i64::from(steps * 2 + 1);
        if best.0 * 10 <= straight * 11 {
            best.1 = 0.0;
        }
        (best.0 * 2 > mean * 3).then_some(best.1)
    }
}

/// The page to read, and by how much it was turned around its middle, in degrees.
pub fn correct(page: &Grey) -> (Grey, f32) {
    let paper = page.paper();
    let mut shades = paper.pixels.clone();
    shades.sort_unstable();
    let [dark, light] = [5, 95].map(|part| u32::from(shades[(shades.len() - 1) * part / 100]));
    let is_uneven = dark * 100 < light * 85 || light < 200;
    let lit = is_uneven.then(|| page.lit(&paper));
    let angle = {
        let page = lit.as_ref().unwrap_or(page);
        page.shrink(SMALL).angle()
    };
    if angle == 0.0 {
        return (lit.unwrap_or_else(|| page.clone()), 0.0);
    }
    (lit.as_ref().unwrap_or(page).turned(angle), angle)
}

/// The marks of a page that have the size of letters, by their middle, from 0 to 1.
pub fn letters(page: &Grey) -> Vec<(f32, f32)> {
    let page = page.shrink(MEDIUM);
    let (width, height) = (page.width, page.height);
    let mut is_ink: Vec<bool> = page.pixels.iter().map(|shade| *shade < INK).collect();
    let mut found = Vec::new();
    let mut waiting = Vec::new();
    for start in 0..is_ink.len() {
        if !std::mem::take(&mut is_ink[start]) {
            continue;
        }
        waiting.push(start);
        let (mut left, mut right, mut top, mut bottom) = (width, 0, height, 0);
        let mut count = 0;
        while let Some(at) = waiting.pop() {
            let (x, y) = (at % width, at / width);
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
            count += 1;
            for y in y.saturating_sub(1)..(y + 2).min(height) {
                for x in x.saturating_sub(1)..(x + 2).min(width) {
                    if std::mem::take(&mut is_ink[y * width + x]) {
                        waiting.push(y * width + x);
                    }
                }
            }
        }
        let (across, down) = (right - left + 1, bottom - top + 1);
        if (6..=45).contains(&down) && (2..=60).contains(&across) && count >= 12 {
            found.push((
                (left + right + 1) as f32 / 2.0 / width as f32,
                (top + bottom + 1) as f32 / 2.0 / height as f32,
            ));
        }
    }
    found
}

/// Whether a page may be read better: it was read with difficulty, its lines are not
/// straight, or many of its letters are outside the words that were found. Measured in
/// `docs/search.md`.
pub fn is_doubtful(reading: &Reading, letters: &[(f32, f32)]) -> bool {
    // Nothing to read, or nearly.
    letters.len() >= 30
        && (reading.confidence() < HESITANT
            || lean(reading) > 0.45
            || outside(reading, letters) > 0.15)
}

/// How much the long lines lean, in degrees: more than a little, the paper is bent.
fn lean(reading: &Reading) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for line in &reading.lines {
        let words = &line.1;
        let (Some(first), Some(last)) = (words.first(), words.last()) else {
            continue;
        };
        let length = (last.0 + last.2 - first.0) as f32;
        if words.len() < 4 || length * 8.0 < reading.width as f32 {
            continue;
        }
        let middles = || {
            let middle = |start: i32, size: i32| start as f32 + size as f32 / 2.0;
            words
                .iter()
                .map(move |w| (middle(w.0, w.2), middle(w.1, w.3)))
        };
        let count = words.len() as f32;
        let mean = |values: f32| values / count;
        let across = mean(middles().map(|(x, _)| x).sum());
        let down = mean(middles().map(|(_, y)| y).sum());
        let (product, square) = middles().fold((0.0, 0.0), |(product, square), (x, y)| {
            let x = x - across;
            (product + x * (y - down), square + x * x)
        });
        if square > 0.0 {
            sum += (product / square).atan().to_degrees().abs() * length;
            weight += length;
        }
    }
    if weight > 0.0 {
        sum / weight
    } else {
        0.0
    }
}

/// The share of the letters that are in no word.
fn outside(reading: &Reading, letters: &[(f32, f32)]) -> f32 {
    let (width, height) = (reading.width as f32, reading.height as f32);
    // A little around the words, for accents.
    let margin = height.max(width) / 500.0;
    let words: Vec<[f32; 4]> = reading
        .lines
        .iter()
        .flat_map(|line| &line.1)
        .filter(|word| word.4 >= 30)
        .map(|word| {
            let [left, top, across, down] = [word.0, word.1, word.2, word.3].map(|n| n as f32);
            [
                left - margin,
                top - margin,
                left + across + margin,
                top + down + margin,
            ]
        })
        .collect();
    let is_outside = |(x, y): &&(f32, f32)| {
        let (x, y) = (x * width, y * height);
        !words.iter().any(|[left, top, right, bottom]| {
            *left <= x && x <= *right && *top <= y && y <= *bottom
        })
    };
    letters.iter().filter(is_outside).count() as f32 / letters.len().max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scans::tesseract::{Line, Word};

    /// A page with rows of small marks, that lean by this many degrees.
    fn page(degrees: f32, paper: impl Fn(f32) -> f32) -> Grey {
        bent_page(degrees, 0.0, paper)
    }

    /// Its rows go up by this many pixels in the middle too.
    fn bent_page(degrees: f32, bend: f32, paper: impl Fn(f32) -> f32) -> Grey {
        let (width, height) = (900, 1200);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let (across, down) = (x as f32 - 450.0, y as f32 - 600.0);
                let bent = (across / 450.0 * std::f32::consts::FRAC_PI_2).cos() * bend;
                let row = down * cos - across * sin + 600.0 + bent;
                let column = across * cos + down * sin + 450.0;
                let is_text = (150.0..1050.0).contains(&row) && (150.0..750.0).contains(&column);
                let is_ink = is_text && row % 30.0 < 12.0 && column % 12.0 < 8.0;
                let shade = if is_ink { 0.1 } else { 1.0 };
                pixels.push((shade * paper(x as f32 / width as f32)) as u8);
            }
        }
        Grey {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn a_page_is_turned_and_its_light_made_even() {
        let clean = page(0.0, |_| 250.0);
        let (same, angle) = correct(&clean);
        assert_eq!(angle, 0.0);
        assert!(same.pixels == clean.pixels);

        for degrees in [-6.0, 2.5] {
            let (straight, angle) = correct(&page(degrees, |_| 250.0));
            assert!((angle - degrees).abs() < 0.25, "{degrees} {angle}");
            assert_eq!(straight.shrink(SMALL).angle(), 0.0);
        }

        // Bent, its lines lean on each side, but not on the whole.
        let (_, angle) = correct(&bent_page(0.0, 40.0, |_| 250.0));
        assert_eq!(angle, 0.0);

        // From white to dark grey.
        let (even, angle) = correct(&page(0.0, |x| 240.0 - 150.0 * x));
        assert_eq!(angle, 0.0);
        let shade = |x: usize| even.pixels[140 * even.width + x];
        assert!(shade(20) > 230 && shade(880) > 230);
        let ink = even.pixels.iter().filter(|shade| **shade < INK).count();
        let expected = clean.pixels.iter().filter(|shade| **shade < INK).count();
        assert!(ink.abs_diff(expected) * 20 < expected, "{ink} {expected}");
    }

    #[test]
    fn images_are_read_as_they_are_written() {
        let image = page(0.0, |_| 250.0);
        let read = Grey::parse(&image.to_pnm()).unwrap();
        assert!(read.pixels == image.pixels && read.width == 900);
        for wrong in [
            &b"P6\n1 1\n255\nabc"[..],
            b"P5\n2 2\n255\nab",
            b"P5\n0 0\n255\n",
            b"P5",
            b"P5\n99999999999 99999999999\n255\n",
            b"",
        ] {
            assert!(Grey::parse(wrong).is_err());
        }
    }

    #[test]
    fn a_page_is_doubtful_when_letters_or_lines_are_lost() {
        let image = page(0.0, |_| 250.0);
        let letters = letters(&image);
        assert_eq!(letters.len(), 30 * 51);
        // One word for ten marks.
        let read = |rows: usize, confidence: u8, bend: i32| Reading {
            width: 900,
            height: 1200,
            lines: (0..rows as i32)
                .map(|row| {
                    let word = |i| {
                        Word(
                            150 + i * 120,
                            150 + row * 30 + i * bend,
                            118,
                            12,
                            confidence,
                            "mot".into(),
                        )
                    };
                    Line(1, (0..5).map(word).collect())
                })
                .collect(),
            ..Reading::default()
        };
        assert!(!is_doubtful(&read(30, 95, 0), &letters));
        assert!(is_doubtful(&read(30, 80, 0), &letters));
        assert!(is_doubtful(&read(20, 95, 0), &letters));
        assert!(is_doubtful(&read(30, 95, 3), &letters));
        assert!(is_doubtful(&Reading::default(), &letters));
        // A blank page.
        assert!(!is_doubtful(&Reading::default(), &letters[..5]));
    }
}
