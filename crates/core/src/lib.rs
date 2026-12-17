//! Design model and stitch generation.
//!
//! The pipeline is `project JSON -> [model] -> [generate] -> blocks of runs ->
//! [compile] -> jef::Design -> JEF bytes`. The JSON project format is the
//! source of truth; JEF is a compile target and cannot be turned back into a
//! project.
//!
//! Project coordinates are millimetres, origin at the hoop center, +y down.

// `!(x > 0.0)` is deliberate throughout: unlike `x <= 0.0` it also rejects NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod compile;
pub mod digitize;
mod error;
pub mod generate;
mod knockout;
pub mod model;
mod order;
pub mod preview;
mod skeleton;
pub mod store;
pub mod svg;
pub mod text;

pub use compile::{Compiled, Stats, compile};
pub use error::Error;
pub use model::Project;
