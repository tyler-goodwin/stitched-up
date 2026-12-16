#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("thread index {0} is not in the Janome palette (1..=78)")]
    BadThread(u8),
    #[error(
        "design lists {threads} threads but has {changes} color changes (need threads = changes + 1)"
    )]
    ThreadMismatch { threads: usize, changes: usize },
    #[error("design has no stitches")]
    Empty,
    #[error("invalid date {0:?}: expected 14 digits, YYYYMMDDHHMMSS")]
    BadDate(String),
    #[error("not a valid JEF file: {0}")]
    Invalid(&'static str),
    #[error("JEF file is truncated")]
    Truncated,
}
