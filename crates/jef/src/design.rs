/// One step of the needle path. Positions are absolute, in 0.1 mm, +y down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Move the needle to a position, sewing.
    Stitch { x: i32, y: i32 },
    /// Move the needle to a position without sewing.
    Jump { x: i32, y: i32 },
    /// Cut the thread (written as a run of zero-length jumps).
    Trim,
    /// Stop for the next thread in [`Design::threads`].
    ColorChange,
}

/// A machine-level embroidery design: a thread list and a needle path.
///
/// `threads` holds JEF palette indices (see [`crate::palette`]) and must have
/// exactly one more entry than there are [`Op::ColorChange`] ops. The needle
/// starts at the origin (hoop center).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Design {
    pub threads: Vec<u8>,
    pub ops: Vec<Op>,
}

impl Design {
    /// Bounding box of the sewn stitches as `(min_x, min_y, max_x, max_y)`.
    /// Falls back to jump targets if there are no stitches.
    pub fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let fold = |pts: &mut dyn Iterator<Item = (i32, i32)>| {
            pts.fold(None, |b: Option<(i32, i32, i32, i32)>, (x, y)| {
                Some(match b {
                    None => (x, y, x, y),
                    Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
                })
            })
        };
        let stitches = self.ops.iter().filter_map(|op| match *op {
            Op::Stitch { x, y } => Some((x, y)),
            _ => None,
        });
        fold(&mut stitches.clone()).or_else(|| {
            fold(&mut self.ops.iter().filter_map(|op| match *op {
                Op::Jump { x, y } => Some((x, y)),
                _ => None,
            }))
        })
    }

    pub fn stitch_count(&self) -> usize {
        self.ops
            .iter()
            .filter(|o| matches!(o, Op::Stitch { .. }))
            .count()
    }

    pub fn color_changes(&self) -> usize {
        self.ops
            .iter()
            .filter(|o| matches!(o, Op::ColorChange))
            .count()
    }
}
