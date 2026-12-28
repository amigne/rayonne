//! Compares two readings of a page without knowing its text: the better one has more
//! letters in words that exist. The words are those that Tesseract has for its languages.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use tokio::process::Command;

use super::straight::HESITANT;
use super::tesseract::Reading;

const TIMEOUT: Duration = Duration::from_secs(60);
/// The second reading must bring more than this, for a page.
const LEAST_LETTERS: i64 = 8;
const LEAST_PERCENT: i64 = 3;
/// Old words are in no list. When the two readings are this close, what the engines say
/// of themselves decides: the first one hesitated, and the second one is sure.
const CLOSE_PERCENT: i64 = 5;
const SURE: f32 = 95.0;

/// The words of one or several languages, in small letters.
#[derive(Default)]
pub struct Words(HashSet<Box<str>>);

/// How many letters are in words that exist, and in others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Share {
    known: i64,
    unknown: i64,
}

impl Share {
    fn worth(self) -> i64 {
        self.known - self.unknown
    }

    /// Most of the text is in words that do not exist, or there is none.
    pub fn is_poor(self) -> bool {
        self.known <= self.unknown
    }
}

impl Words {
    /// Those of languages such as `fra+eng`. None if the tools or the lists are not there.
    pub async fn load(data: &Path, languages: &str) -> Option<Self> {
        let mut words = HashSet::new();
        for language in languages.split('+') {
            match list(data, language).await {
                Ok(list) => words.extend(list.lines().map(|word| fold(word.trim()).into())),
                Err(e) => {
                    tracing::debug!(language, error = %format!("{e:#}"), "no list of words");
                    return None;
                }
            }
        }
        Some(Self(words))
    }

    pub fn share(&self, reading: &Reading) -> Share {
        let text = fold(&reading.text())
            .replace("-\n", "")
            .replace("\u{ad}\n", "");
        let mut share = Share {
            known: 0,
            unknown: 0,
        };
        for word in text.split(|c: char| !c.is_alphabetic()) {
            match word.chars().count() as i64 {
                0 | 1 => {}
                length if self.0.contains(word) => share.known += length,
                length => share.unknown += length,
            }
        }
        share
    }

    /// Whether the second reading is better. When in doubt, it is not.
    pub fn prefers(&self, first: &Reading, second: &Reading) -> bool {
        let [one, other] = [first, second].map(|reading| self.share(reading));
        let better = other.worth() - one.worth();
        let letters = one.known + one.unknown;
        better > LEAST_LETTERS.max(one.worth().abs() * LEAST_PERCENT / 100)
            || better * 100 >= -letters * CLOSE_PERCENT
                && letters > 0
                && first.confidence() < HESITANT
                && second.confidence() >= SURE
    }

    #[cfg(test)]
    pub fn of(words: &[&str]) -> Self {
        Self(words.iter().map(|word| fold(word).into()).collect())
    }
}

fn fold(text: &str) -> String {
    text.to_lowercase().replace('ſ', "s")
}

/// The words of a language, one in each line.
async fn list(data: &Path, language: &str) -> Result<String> {
    /// Removed whatever happens.
    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }
    let folder = std::env::temp_dir().join(format!("rayonne-words-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&folder).context("temporary folder")?;
    let folder = Folder(folder);
    let model = data.join(format!("{language}.traineddata"));
    let [letters, words, out] =
        ["lstm-unicharset", "lstm-word-dawg", "words"].map(|name| folder.0.join(name));
    // The names of the parts are at the end of those of the files.
    let [letters, words] = [letters, words].map(|path| {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        path.with_file_name(format!("{language}.{name}"))
    });
    run(
        "combine_tessdata",
        &[Path::new("-e"), &model, &letters, &words],
    )
    .await?;
    run("dawg2wordlist", &[&letters, &words, &out]).await?;
    std::fs::read_to_string(&out).context("list of words")
}

async fn run(tool: &str, arguments: &[&Path]) -> Result<()> {
    let output = Command::new(tool)
        .args(arguments)
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, output).await??;
    ensure!(
        output.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scans::tesseract::{Line, Word};

    fn read(lines: &[&str]) -> Reading {
        let line = |text: &&str| {
            let word = |word: &str| Word(0, 0, 10, 10, 90, word.into());
            Line(1, text.split(' ').map(word).collect())
        };
        Reading {
            lines: lines.iter().map(line).collect(),
            ..Reading::default()
        }
    }

    #[test]
    fn the_text_with_more_words_that_exist_is_better() {
        let words = Words::of(&["Une", "vieille", "maison", "dormait", "encore", "liste"]);
        let whole = read(&["Une vieille mai-", "ſon dormait encore."]);
        let share = words.share(&whole);
        assert_eq!((share.known, share.unknown), (29, 0));
        assert!(!share.is_poor());

        let cut = read(&["Une vieille mai-"]);
        assert!(words.prefers(&cut, &whole));
        assert!(!words.prefers(&whole, &cut));
        // Hardly better: the first one stays.
        assert!(!words.prefers(
            &read(&["Une vieille maison dormait encorc"]),
            &read(&["Une vieille maison dormait"])
        ));

        // An old text: the engines decide.
        let old = |confidence| {
            let mut reading = read(&["Une vicille maifon dormoit encore."]);
            for word in &mut reading.lines[0].1 {
                word.4 = confidence;
            }
            reading
        };
        assert!(words.prefers(&old(70), &old(97)));
        assert!(!words.prefers(&old(90), &old(97)));
        assert!(!words.prefers(&old(70), &old(90)));

        let garbage = read(&["Unc vicillc rnaison"]);
        assert!(words.share(&garbage).is_poor());
        assert!(words.prefers(&garbage, &cut));
        assert!(words.share(&Reading::default()).is_poor());
    }
}
