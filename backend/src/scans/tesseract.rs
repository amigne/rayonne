//! Recognises the text of an image with Tesseract, in a process of its own whose memory,
//! time and priority are limited.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::poppler::{self, Input, PdfError};

pub const NAME: &str = "tesseract";
const TIMEOUT: Duration = Duration::from_secs(300);
const MAX_OUTPUT: u64 = 16 << 20;
/// Kilobytes and seconds of processor. A page needs about 100 MB and 2 seconds. The first limit of
/// time that is met does not end with SIGKILL, which comes from the system.
pub(super) const LIMITS: &str = "{ echo 1000 >/proc/self/oom_score_adj; } 2>/dev/null; \
     ulimit -c 0; ulimit -v 2000000 2>/dev/null; ulimit -t 125; ulimit -S -t 120; \
     exec nice -n 10 \"$@\"";

/// What is installed.
#[derive(Clone, Debug, PartialEq)]
pub struct Engine {
    pub version: String,
    pub languages: Vec<String>,
    /// Where its languages are.
    pub data: PathBuf,
}

/// Position in the image, confidence from 0 to 100, and text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word(pub i32, pub i32, pub i32, pub i32, pub u8, pub String);

/// The number of its paragraph, and its words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line(pub u32, pub Vec<Word>);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub width: u32,
    pub height: u32,
    /// By how much the page was turned around its middle before, in degrees: its lines
    /// leaned down to the right by this angle.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub angle: f32,
    pub lines: Vec<Line>,
}

fn is_zero(angle: &f32) -> bool {
    *angle == 0.0
}

impl Reading {
    /// The mean of that of the words, the long ones counting more.
    pub fn confidence(&self) -> f32 {
        let words = self.lines.iter().flat_map(|line| &line.1);
        let (sum, length) = words.fold((0, 0), |(sum, length), word| {
            let chars = word.5.chars().count();
            (sum + chars * usize::from(word.4), length + chars)
        });
        sum as f32 / length.max(1) as f32
    }

    /// Its text, with an empty line between paragraphs.
    pub fn text(&self) -> String {
        let mut text = String::new();
        let mut paragraph = None;
        for Line(number, words) in &self.lines {
            if paragraph.is_some_and(|p| p != number) {
                text.push('\n');
            }
            paragraph = Some(number);
            let words: Vec<&str> = words.iter().map(|word| word.5.as_str()).collect();
            text.push_str(&words.join(" "));
            text.push('\n');
        }
        text
    }
}

/// Runs a tool with limits, on what it reads from its input.
pub async fn limited(
    tool: &[&str],
    input: impl Into<Input<'_>>,
    max: u64,
) -> Result<Vec<u8>, PdfError> {
    let arguments = [&["-c", LIMITS, "sh"], tool].concat();
    poppler::run_whole("sh", &arguments, input, max, TIMEOUT).await
}

/// Null if Tesseract is not installed.
pub async fn installed() -> Option<Engine> {
    let ask = |option: &'static str| async move {
        let mut command = tokio::process::Command::new(NAME);
        let output = command.arg(option).kill_on_drop(true).output();
        let output = tokio::time::timeout(Duration::from_secs(20), output).await;
        let output = output.ok()?.ok().filter(|o| o.status.success())?;
        // Older versions answer on the other channel.
        let text = [output.stdout, output.stderr].concat();
        Some(String::from_utf8_lossy(&text).into_owned())
    };
    let version = ask("--version").await?;
    let version = version
        .lines()
        .find_map(|line| line.strip_prefix("tesseract "))?;
    let languages = ask("--list-langs").await?;
    // List of available languages in "/usr/share/tessdata/" (6):
    let data = languages.split('"').nth(1).unwrap_or_default().into();
    let languages = languages.lines().skip(1).map(str::trim);
    let languages: Vec<String> = languages
        .filter(|name| !name.is_empty() && !name.contains(' '))
        .map(String::from)
        .collect();
    let engine = Engine {
        version: version.trim().to_string(),
        languages,
        data,
    };
    let can_read = engine.reads().next().is_some();
    can_read.then_some(engine)
}

impl Engine {
    /// The languages, less what finds the direction of the text.
    pub fn reads(&self) -> impl Iterator<Item = &str> {
        let languages = self.languages.iter().map(String::as_str);
        languages.filter(|name| *name != "osd" && *name != "equ")
    }

    pub fn has(&self, language: &str) -> bool {
        self.reads().any(|name| name == language)
    }

    /// Reads an image in the PNM format.
    pub async fn read(&self, image: &[u8], languages: &str) -> Result<Reading, PdfError> {
        // With the direction of the page, if it can be known.
        let mode = match self.languages.iter().any(|name| name == "osd") {
            true => "1",
            false => "3",
        };
        let tool = [
            NAME, "stdin", "stdout", "-l", languages, "--psm", mode, "--dpi", "300", "tsv",
        ];
        let table = limited(&tool, image, MAX_OUTPUT).await?;
        parse(&String::from_utf8_lossy(&table)).map_err(PdfError::File)
    }
}

/// Reads a table with one line for the page, and for each of its blocks, paragraphs,
/// lines and words.
fn parse(table: &str) -> Result<Reading> {
    let mut reading = Reading::default();
    let mut paragraphs = 0;
    for row in table.lines().skip(1) {
        let cells: Vec<&str> = row.splitn(12, '\t').collect();
        let [level, .., confidence, word] = cells[..] else {
            continue;
        };
        let number = |i: usize| cells[i].parse::<i32>().context("table of Tesseract");
        match level {
            "1" => {
                reading.width = number(8)?.unsigned_abs();
                reading.height = number(9)?.unsigned_abs();
            }
            "3" => paragraphs += 1,
            "4" => reading.lines.push(Line(paragraphs, Vec::new())),
            "5" => {
                let word = word.replace('\0', "");
                let Some(line) = reading.lines.last_mut() else {
                    continue;
                };
                if !word.trim().is_empty() {
                    let confidence: f32 = confidence.parse().unwrap_or(0.0);
                    line.1.push(Word(
                        number(6)?,
                        number(7)?,
                        number(8)?,
                        number(9)?,
                        confidence.clamp(0.0, 100.0).round() as u8,
                        word.trim().to_string(),
                    ));
                }
            }
            _ => {}
        }
    }
    reading.lines.retain(|line| !line.1.is_empty());
    Ok(reading)
}

/// The names that Tesseract gives to languages, from the codes of a record.
pub fn names(code: &str) -> &str {
    match code {
        "nob" | "nno" => "nor",
        "zho" | "cmn" => "chi_sim",
        "pes" => "fas",
        "arb" => "ara",
        "ekk" => "est",
        "lvs" => "lav",
        "zsm" => "msa",
        code => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_becomes_lines_and_paragraphs() {
        let table = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\t\
            height\tconf\ttext\n\
            1\t1\t0\t0\t0\t0\t0\t0\t1240\t1754\t-1\t\n\
            2\t1\t1\t0\t0\t0\t10\t20\t100\t30\t-1\t\n\
            3\t1\t1\t1\t0\t0\t10\t20\t100\t30\t-1\t\n\
            4\t1\t1\t1\t1\t0\t10\t20\t100\t30\t-1\t\n\
            5\t1\t1\t1\t1\t1\t10\t20\t40\t30\t96.4\tÇa\n\
            5\t1\t1\t1\t1\t2\t60\t20\t40\t30\t90\tva-\n\
            4\t1\t1\t1\t2\t0\t10\t60\t100\t30\t-1\t\n\
            5\t1\t1\t1\t2\t1\t10\t60\t40\t30\t50\tcille\n\
            3\t1\t1\t2\t0\t0\t10\t90\t100\t30\t-1\t\n\
            4\t1\t1\t2\t1\t0\t10\t90\t100\t30\t-1\t\n\
            5\t1\t1\t2\t1\t1\t10\t90\t40\t30\t95\t \n\
            4\t1\t1\t2\t2\t0\t10\t90\t100\t30\t-1\t\n\
            5\t1\t1\t2\t2\t1\t10\t90\t40\t30\t95\tFin.\n";
        let reading = parse(table).unwrap();
        assert_eq!((reading.width, reading.height), (1240, 1754));
        assert_eq!(reading.text(), "Ça va-\ncille\n\nFin.\n");
        assert_eq!(reading.lines[0].1[0], Word(10, 20, 40, 30, 96, "Ça".into()));
        // 2 letters at 96, 3 at 90, 5 at 50 and 4 at 95.
        assert_eq!(reading.confidence().round(), 78.0);
        let json = serde_json::to_string(&reading.lines[1]).unwrap();
        assert_eq!(json, r#"[1,[[10,60,40,30,50,"cille"]]]"#);
        assert_eq!(parse("").unwrap().confidence(), 0.0);
    }
}
