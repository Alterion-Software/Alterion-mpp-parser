//! A reader for Microsoft Project's `.mpp` files.
//!
//! The outer container is an OLE Compound File, which is documented and handled
//! by the `cfb` crate. Everything inside it is Microsoft's own layout, worked
//! out from the bytes on disk: a set of parallel streams per table, described
//! in [`blocks`].
//!
//! Only MPP14 (Project 2010 and later) is read. Earlier generations are
//! recognised and reported by name, so the caller can tell the user what to do
//! rather than failing vaguely.
//!
//! ```no_run
//! let plan = alterion_mpp_parser::read("plan.mpp")?;
//! for task in plan.ordered_tasks() {
//!     println!("{:?}", task.name);
//! }
//! # Ok::<(), alterion_mpp_parser::MppError>(())
//! ```

pub mod blocks;
pub mod container;
pub mod model;
pub mod reader;

pub use container::Generation;
pub use model::{Booking, Constraint, LinkKind, Plan, Predecessor, Properties, Resource, Task};

use std::io::{Read, Seek};
use std::path::Path;

#[derive(Debug)]
pub enum MppError {
    Io(std::io::Error),
    /// Not an OLE compound file at all.
    NotCompound(String),
    /// A Project file, but of a generation this reader does not cover.
    UnsupportedGeneration { found: String },
    /// The file needs a password to be read.
    PasswordProtected,
    /// A stream the reader expected is not there.
    MissingStream(String),
    /// The container is intact but its contents do not add up.
    Malformed(String),
}

impl std::fmt::Display for MppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MppError::Io(e) => write!(f, "{e}"),
            MppError::NotCompound(detail) => {
                write!(f, "This is not a Microsoft Project file ({detail}).")
            }
            MppError::UnsupportedGeneration { found } => write!(
                f,
                "This file is {found}. Only Project 2010 and later can be read directly. \
                 Open it in Project and use File, Save As, XML Format (*.xml) instead."
            ),
            MppError::PasswordProtected => write!(
                f,
                "This plan is password protected, so its contents cannot be read."
            ),
            MppError::MissingStream(name) => {
                write!(f, "The file is missing the {name} section.")
            }
            MppError::Malformed(detail) => write!(f, "The file could not be read: {detail}"),
        }
    }
}

impl std::error::Error for MppError {}

impl From<std::io::Error> for MppError {
    fn from(e: std::io::Error) -> Self {
        MppError::Io(e)
    }
}

/// Read a plan from a path.
pub fn read(path: impl AsRef<Path>) -> Result<Plan, MppError> {
    let file = std::fs::File::open(path)?;
    read_from(file)
}

/// Read a plan from anything seekable, which is what the container needs.
pub fn read_from<F: Read + Seek>(source: F) -> Result<Plan, MppError> {
    let mut container = container::Container::open(source)?;
    reader::read_plan(&mut container)
}

/// Read a plan already in memory.
pub fn read_bytes(bytes: &[u8]) -> Result<Plan, MppError> {
    read_from(std::io::Cursor::new(bytes.to_vec()))
}
