//! What was decided for each part of a file, and why.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Most decisions that are kept for one file.
const MAX: usize = 2000;

/// Reasons, whose names are kept in the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    // Files of the archive.
    /// Nothing in the book refers to it.
    RemovedUnused,
    /// Left behind by a program or a system.
    RemovedJunk,
    /// Nothing refers to it, but the book lists it.
    KeptListed,
    /// The same, and a script of the book could look for it.
    KeptScript,
    /// A script or an unknown file names it.
    KeptNamed,
    /// Protected, such as a font.
    KeptProtected,

    // EPUB files inside this one: other books.
    /// Added to the library, and removed from here.
    EpubTaken,
    /// Added to the library, and kept here: something in the book leads to it.
    EpubCopied,
    /// Removed from here: the library has it already.
    EpubKnown,
    /// The same, but something in the book leads to it.
    EpubKnownKept,
    /// Kept here: the library only has it in the trash, which can be emptied.
    EpubKnownTrash,
    /// The book that holds it is in the trash.
    EpubInTrash,
    /// It cannot be read as a book, or is protected.
    EpubUnreadable,
    /// Too many of them, or too deep in each other.
    EpubLimit,

    // Copies.
    Merged,
    /// A script may use its name.
    CopyScript,
    /// It is referred to in a way that cannot be changed safely.
    CopyReference,
    /// The book gives it a role of its own, or another type.
    CopyRole,
    /// Its own references would lead elsewhere.
    CopyRelative,

    // Images.
    Compressed,
    Converted,
    ImageNotSmaller,
    ImagePixels,
    ImageUnreadable,
    ImageFormat,
    /// It would need another name, which cannot be changed safely.
    ImageName,
    /// The pages would come in another order.
    ImageOrder,
    ImageNoTool,
    /// Those before it took all the time that a file may take.
    ImageNoTime,
}

impl Code {
    /// As in the database.
    pub fn name(self) -> String {
        let name = serde_json::to_value(self).ok();
        name.and_then(|n| Some(n.as_str()?.to_string()))
            .unwrap_or_default()
    }
}

/// Decisions that can be asked for together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// What was not done, and why.
    Kept,
    Removed,
    Merged,
    Images,
    /// EPUB files that were inside others.
    Epubs,
}

impl Kind {
    pub fn codes(self) -> &'static [Code] {
        use Code::*;
        match self {
            Self::Removed => &[RemovedUnused, RemovedJunk],
            Self::Merged => &[Merged],
            Self::Images => &[Compressed, Converted],
            Self::Epubs => &[
                EpubTaken,
                EpubCopied,
                EpubKnown,
                EpubKnownKept,
                EpubKnownTrash,
                EpubInTrash,
                EpubUnreadable,
                EpubLimit,
            ],
            Self::Kept => &[
                EpubKnownTrash,
                EpubInTrash,
                EpubUnreadable,
                EpubLimit,
                KeptListed,
                KeptScript,
                KeptNamed,
                KeptProtected,
                CopyScript,
                CopyReference,
                CopyRole,
                CopyRelative,
                ImageNotSmaller,
                ImagePixels,
                ImageUnreadable,
                ImageFormat,
                ImageName,
                ImageOrder,
                ImageNoTool,
                ImageNoTime,
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub code: Code,
    /// Name in the archive.
    pub file: String,
    /// The file that takes its place.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub to: Option<String>,
    /// Sizes in the archive.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub after: Option<u64>,
    /// The book that an EPUB file became, or was already.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub book: Option<Uuid>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Log {
    pub decisions: Vec<Decision>,
    /// How many are not in the list.
    pub left_out: usize,
}

impl Log {
    pub fn add(&mut self, code: Code, file: &str, to: Option<&str>, sizes: Option<(u64, u64)>) {
        if self.decisions.len() >= MAX {
            self.left_out += 1;
            return;
        }
        self.decisions.push(Decision {
            code,
            file: short(file),
            to: to.map(short),
            before: sizes.map(|s| s.0),
            after: sizes.map(|s| s.1),
            book: None,
        });
    }

    /// What became of the EPUB files comes first, and is always there.
    pub fn put_first(&mut self, mut decisions: Vec<Decision>) {
        self.left_out += decisions.len().saturating_sub(MAX);
        decisions.truncate(MAX);
        let room = MAX - decisions.len();
        self.left_out += self.decisions.len().saturating_sub(room);
        self.decisions.truncate(room);
        decisions.append(&mut self.decisions);
        self.decisions = decisions;
    }
}

/// PostgreSQL refuses NUL.
pub fn short(name: &str) -> String {
    name.replace('\0', "").chars().take(300).collect()
}
