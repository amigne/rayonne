//! What was decided for each part of a file, and why.

use serde::{Deserialize, Serialize};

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
    /// A script or an unknown file names it.
    KeptNamed,
    /// Protected, such as a font.
    KeptProtected,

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
}

impl Kind {
    pub fn codes(self) -> &'static [Code] {
        use Code::*;
        match self {
            Self::Removed => &[RemovedUnused, RemovedJunk],
            Self::Merged => &[Merged],
            Self::Images => &[Compressed, Converted],
            Self::Kept => &[
                KeptListed,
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
        // PostgreSQL refuses NUL.
        let name = |name: &str| name.replace('\0', "").chars().take(300).collect();
        self.decisions.push(Decision {
            code,
            file: name(file),
            to: to.map(name),
            before: sizes.map(|s| s.0),
            after: sizes.map(|s| s.1),
        });
    }
}
