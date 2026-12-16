//! Reader and writer for Janome `.jef` embroidery files.
//!
//! Coordinates in a [`Design`] are integers in 0.1 mm units, relative to the
//! hoop center, with +x to the right and +y **down** (screen orientation).
//! The writer takes care of JEF's inverted Y axis and of splitting moves that
//! are too long for a single JEF stitch record.

mod design;
mod error;
mod hoop;
pub mod palette;
mod reader;
mod writer;

pub use design::{Design, Op};
pub use error::Error;
pub use hoop::Hoop;
pub use reader::{Jef, read};
pub use writer::{WriteOptions, now_utc, write};
