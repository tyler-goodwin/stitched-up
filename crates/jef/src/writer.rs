use crate::palette::PALETTE_LEN;
use crate::{Design, Error, Hoop, Op};
use std::time::{SystemTime, UNIX_EPOCH};

/// Fixed size of the JEF header, before the color tables.
const HEADER_LEN: usize = 0x74;
/// Largest per-record delta; -128 is avoided so the Y flip can't overflow.
const MAX_DELTA: i32 = 127;
/// Thread "type" value written for every color.
const THREAD_TYPE: i32 = 0x0D;
/// Zero-length jumps written for a trim.
const TRIM_JUMPS: usize = 3;

#[derive(Debug, Clone, Default)]
pub struct WriteOptions {
    pub hoop: Hoop,
    /// Creation timestamp, `YYYYMMDDHHMMSS`. Defaults to the current UTC time.
    pub date: Option<String>,
}

/// Current UTC time formatted as `YYYYMMDDHHMMSS`.
pub fn now_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to (year, month, day); Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

fn put(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Serialize a design to JEF bytes.
pub fn write(design: &Design, opts: &WriteOptions) -> Result<Vec<u8>, Error> {
    let changes = design.color_changes();
    if design.threads.len() != changes + 1 {
        return Err(Error::ThreadMismatch {
            threads: design.threads.len(),
            changes,
        });
    }
    if let Some(&t) = design.threads.iter().find(|&&t| t as usize > PALETTE_LEN) {
        return Err(Error::BadThread(t));
    }
    let (min_x, min_y, max_x, max_y) = design.bounds().ok_or(Error::Empty)?;
    let date = opts.date.clone().unwrap_or_else(now_utc);
    if date.len() != 14 || !date.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::BadDate(date));
    }

    let stitches = encode_stitches(design);
    let color_count = design.threads.len();

    let mut out = Vec::with_capacity(HEADER_LEN + color_count * 8 + stitches.len());
    put(&mut out, (HEADER_LEN + color_count * 8) as i32); // offset of stitch data
    put(&mut out, 0x14); // flags
    out.extend_from_slice(date.as_bytes());
    out.extend_from_slice(&[0, 0]);
    put(&mut out, color_count as i32);
    put(&mut out, (stitches.len() / 2) as i32); // 2-byte records, including END
    put(&mut out, opts.hoop as i32);

    // Distances from the hoop center to the design's extents (left, top, right, bottom).
    let half_w = (-min_x).max(max_x).max(0);
    let half_h = (-min_y).max(max_y).max(0);
    for v in [half_w, half_h, half_w, half_h] {
        put(&mut out, v);
    }

    // Clearance between the design and each hoop's edge, in the order the format lists
    // them: 110x110, 50x50, 140x200, and a fourth slot that other writers fill with the
    // 140x200 values. -1 means the design does not fit.
    for (hw, hh) in [(550, 550), (250, 250), (700, 1000), (700, 1000)] {
        let (x, y) = (hw - half_w, hh - half_h);
        let v = if x.min(y) >= 0 { [x, y, x, y] } else { [-1; 4] };
        for n in v {
            put(&mut out, n);
        }
    }

    for &t in &design.threads {
        put(&mut out, t as i32);
    }
    for _ in 0..color_count {
        put(&mut out, THREAD_TYPE);
    }
    debug_assert_eq!(out.len(), HEADER_LEN + color_count * 8);
    out.extend_from_slice(&stitches);
    Ok(out)
}

/// Encode the needle path as JEF stitch records, ending with the END record.
fn encode_stitches(design: &Design) -> Vec<u8> {
    let mut out = Vec::with_capacity(design.ops.len() * 2 + 2);
    let (mut cx, mut cy) = (0i32, 0i32);
    for op in &design.ops {
        match *op {
            Op::Stitch { x, y } => {
                for (dx, dy) in steps(x - cx, y - cy) {
                    out.extend_from_slice(&[dx as i8 as u8, (-dy) as i8 as u8]);
                }
                (cx, cy) = (x, y);
            }
            Op::Jump { x, y } if (x, y) != (cx, cy) => {
                for (dx, dy) in steps(x - cx, y - cy) {
                    out.extend_from_slice(&[0x80, 0x02, dx as i8 as u8, (-dy) as i8 as u8]);
                }
                (cx, cy) = (x, y);
            }
            Op::Jump { .. } => {} // already there; a zero jump would read back as a trim
            Op::Trim => {
                for _ in 0..TRIM_JUMPS {
                    out.extend_from_slice(&[0x80, 0x02, 0, 0]);
                }
            }
            Op::ColorChange => out.extend_from_slice(&[0x80, 0x01, 0, 0]),
        }
    }
    out.extend_from_slice(&[0x80, 0x10]);
    out
}

/// Split a move into pieces that each fit a signed byte per axis. A zero move yields
/// a single zero step, which is how a stitch that lands in place (an anchor) is written.
fn steps(dx: i32, dy: i32) -> Vec<(i32, i32)> {
    let n = ((dx.abs().max(dy.abs()) + MAX_DELTA - 1) / MAX_DELTA).max(1);
    let (mut px, mut py) = (0, 0);
    (1..=n)
        .map(|i| {
            let tx = (dx as f64 * i as f64 / n as f64).round() as i32;
            let ty = (dy as f64 * i as f64 / n as f64).round() as i32;
            let step = (tx - px, ty - py);
            (px, py) = (tx, ty);
            step
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_formatting() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(now_utc().len(), 14);
    }

    #[test]
    fn long_moves_are_split_within_limits() {
        for (dx, dy) in [(0, 0), (127, -127), (128, 0), (-1000, 333), (5, 900)] {
            let s = steps(dx, dy);
            assert_eq!(s.iter().map(|p| p.0).sum::<i32>(), dx);
            assert_eq!(s.iter().map(|p| p.1).sum::<i32>(), dy);
            assert!(s.iter().all(|&(x, y)| x.abs() <= 127 && y.abs() <= 127));
        }
    }
}
