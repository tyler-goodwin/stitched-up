//! Writing a compiled design for other machines: Tajima DST and Brother PES.
//!
//! JEF itself is written by the `jef` crate. Both formats here are written from the same
//! [`jef::Design`], so the stitches are identical; what differs is how moves and colors are stored:
//!
//! - **DST** holds moves of at most 12.1 mm and no thread colors at all, only stops.
//! - **PES** is written as a version 1 file holding only the PEC section, which is the part a
//!   machine sews. Colors are numbers in a fixed 64-thread chart, so each Janome thread becomes
//!   the nearest of those.
//!
//! Neither has been tried on a machine.

use crate::pec_threads::PEC_THREADS;
use crate::{Compiled, Error};
use jef::{Design, Op};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Jef,
    Dst,
    Pes,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Jef, Format::Dst, Format::Pes];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Jef => "jef",
            Format::Dst => "dst",
            Format::Pes => "pes",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Jef => "Janome JEF",
            Format::Dst => "Tajima DST (no colors)",
            Format::Pes => "Brother PES",
        }
    }

    /// The format a file name asks for, by its extension.
    pub fn of(path: &std::path::Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?;
        Format::ALL
            .into_iter()
            .find(|f| ext.eq_ignore_ascii_case(f.extension()))
    }
}

impl Compiled {
    /// The design as a file of the given format. `name` is stored in formats that have a label.
    pub fn to_bytes(&self, format: Format, name: &str) -> Result<Vec<u8>, Error> {
        if format == Format::Jef {
            return self.to_jef(None);
        }
        let Some(bounds) = self.design.bounds() else {
            return Err(jef::Error::Empty.into());
        };
        // Labels are 16 plain ASCII characters.
        let label: String = name
            .chars()
            .map(|c| {
                if c == ' ' || c.is_ascii_graphic() {
                    c
                } else {
                    '_'
                }
            })
            .take(16)
            .collect();
        Ok(match format {
            Format::Pes => pes(&self.design, bounds, &label),
            _ => dst(&self.design, bounds, &label),
        })
    }
}

type Bounds = (i32, i32, i32, i32);

/// A move cut into pieces of at most `max` per axis. Staying put gives one zero piece.
fn pieces(from: (i32, i32), to: (i32, i32), max: i32) -> Vec<(i32, i32)> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let n = ((dx.abs().max(dy.abs()) + max - 1) / max).max(1);
    let at = |i: i32| (dx * i / n, dy * i / n);
    (1..=n)
        .map(|i| {
            let (a, b) = (at(i - 1), at(i));
            (b.0 - a.0, b.1 - a.1)
        })
        .collect()
}

// ---- DST ---------------------------------------------------------------------------------

/// Pieces are cut a little under the 121-unit limit so rounding can't push one over it.
const DST_MAX: i32 = 120;
const DST_HEADER: usize = 512;

/// The bits of one record: for each power of three (1, 3, 9, 27, 81), the byte and the masks for
/// plus and minus.
const DST_X: [(usize, u8, u8); 5] = [
    (0, 0x01, 0x02),
    (1, 0x01, 0x02),
    (0, 0x04, 0x08),
    (1, 0x04, 0x08),
    (2, 0x04, 0x08),
];
const DST_Y: [(usize, u8, u8); 5] = [
    (0, 0x80, 0x40),
    (1, 0x80, 0x40),
    (0, 0x20, 0x10),
    (1, 0x20, 0x10),
    (2, 0x20, 0x10),
];

/// One three-byte record. `dy` is +y down like the design; DST counts up.
fn dst_record(out: &mut Vec<u8>, dx: i32, dy: i32, kind: u8) {
    let mut b = [0, 0, 0x03 | kind];
    for (mut v, bits) in [(dx, DST_X), (-dy, DST_Y)] {
        for (byte, plus, minus) in bits {
            // The next balanced-ternary digit: -1, 0 or 1.
            let digit = (v + 1).rem_euclid(3) - 1;
            match digit {
                1 => b[byte] |= plus,
                -1 => b[byte] |= minus,
                _ => {}
            }
            v = (v - digit) / 3;
        }
        debug_assert_eq!(v, 0, "move too long for a DST record");
    }
    out.extend_from_slice(&b);
}

fn dst(design: &Design, (x0, y0, x1, y1): Bounds, label: &str) -> Vec<u8> {
    const JUMP: u8 = 0x80;
    let mut body = Vec::new();
    let mut at = (0, 0);
    for op in &design.ops {
        match *op {
            Op::Stitch { x, y } => {
                for (dx, dy) in pieces(at, (x, y), DST_MAX) {
                    dst_record(&mut body, dx, dy, 0);
                }
                at = (x, y);
            }
            Op::Jump { x, y } => {
                if (x, y) != at {
                    for (dx, dy) in pieces(at, (x, y), DST_MAX) {
                        dst_record(&mut body, dx, dy, JUMP);
                    }
                }
                at = (x, y);
            }
            // DST has no trim code; machines are set to cut after a few jumps in a row.
            Op::Trim => {
                for (dx, dy) in [(2, 2), (-4, -4), (2, 2)] {
                    dst_record(&mut body, dx, dy, JUMP);
                }
            }
            Op::ColorChange => body.extend_from_slice(&[0, 0, 0xC3]),
        }
    }
    body.extend_from_slice(&[0, 0, 0xF3]);

    let mut head = format!(
        "LA:{label:<16}\rST:{:>7}\rCO:{:>3}\r+X:{:>5}\r-X:{:>5}\r+Y:{:>5}\r-Y:{:>5}\r",
        body.len() / 3,
        design.color_changes(),
        x1.max(0),
        (-x0).max(0),
        (-y0).max(0),
        y1.max(0),
    );
    let sign = |v: i32| if v < 0 { '-' } else { '+' };
    head.push_str(&format!(
        "AX:{}{:>5}\rAY:{}{:>5}\rMX:+    0\rMY:+    0\rPD:******\r",
        sign(at.0),
        at.0.abs(),
        sign(-at.1),
        at.1.abs()
    ));
    let mut out = head.into_bytes();
    out.push(0x1A);
    out.resize(DST_HEADER, b' ');
    out.extend(body);
    out
}

// ---- PES ---------------------------------------------------------------------------------

/// Longest move in one PEC record (12-bit signed).
const PEC_MAX: i32 = 2040;
/// Width and height of the pictures a machine shows.
const ICON: (usize, usize) = (48, 38);

/// The number of the PEC thread nearest to a Janome thread.
fn pec_thread(janome: u8) -> u8 {
    let rgb = jef::palette::color(janome).map_or(0, |c| c.rgb);
    let nearest = (0..PEC_THREADS.len())
        .min_by_key(|&i| crate::threads::distance(rgb, PEC_THREADS[i].0))
        .unwrap_or(0);
    nearest as u8 + 1
}

/// One axis of a move: a byte if it is short, or two with room for the `flag` bits.
fn pec_value(out: &mut Vec<u8>, v: i32, flag: Option<u8>) {
    if flag.is_none() && (-63..=62).contains(&v) {
        out.push((v & 0x7F) as u8);
    } else {
        let v = (v & 0x0FFF) as u16 | 0x8000 | (u16::from(flag.unwrap_or(0)) << 8);
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn pec_stitches(design: &Design) -> Vec<u8> {
    const JUMP: u8 = 0x10;
    const TRIM: u8 = 0x20;
    let mut out = Vec::new();
    let mut at = (0, 0);
    let (mut trim, mut second) = (false, true);
    for op in &design.ops {
        match *op {
            Op::Stitch { x, y } | Op::Jump { x, y } => {
                let jump = matches!(op, Op::Jump { .. });
                if jump && (x, y) == at {
                    continue;
                }
                let flag = jump.then_some(if trim { TRIM } else { JUMP });
                for (dx, dy) in pieces(at, (x, y), PEC_MAX) {
                    pec_value(&mut out, dx, flag);
                    pec_value(&mut out, dy, flag);
                }
                trim = false;
                at = (x, y);
            }
            // Carried by the jump that follows.
            Op::Trim => trim = true,
            Op::ColorChange => {
                out.extend_from_slice(&[0xFE, 0xB0, if second { 2 } else { 1 }]);
                second = !second;
                trim = false;
            }
        }
    }
    out.push(0xFF);
    out
}

/// A one-bit picture of the stitches of thread `only` (or of all of them) for the machine's
/// screen, in the design's proportions.
fn icon(design: &Design, (x0, y0, x1, y1): Bounds, only: Option<usize>) -> Vec<u8> {
    let (w, h) = ICON;
    let mut bits = vec![0u8; w / 8 * h];
    let room = (w as f64 - 6.0, h as f64 - 6.0);
    let scale = (room.0 / f64::from((x1 - x0).max(1))).min(room.1 / f64::from((y1 - y0).max(1)));
    let mid = (f64::from(x0 + x1) / 2.0, f64::from(y0 + y1) / 2.0);
    let mut block = 0;
    for op in &design.ops {
        match *op {
            Op::ColorChange => block += 1,
            Op::Stitch { x, y } if only.is_none_or(|o| o == block) => {
                let px = (w as f64 / 2.0 + (f64::from(x) - mid.0) * scale) as usize;
                let py = (h as f64 / 2.0 + (f64::from(y) - mid.1) * scale) as usize;
                if px < w && py < h {
                    bits[py * (w / 8) + px / 8] |= 1 << (px % 8);
                }
            }
            _ => {}
        }
    }
    bits
}

fn pes(design: &Design, bounds: Bounds, label: &str) -> Vec<u8> {
    let (x0, y0, x1, y1) = bounds;
    // The short version 1 header: a signature and where the PEC section starts.
    let mut out = b"#PES0001".to_vec();
    out.extend_from_slice(&22u32.to_le_bytes());
    out.resize(22, 0);

    // PEC header, 512 bytes.
    let start = out.len();
    out.extend_from_slice(format!("LA:{label:<16}\r").as_bytes());
    out.extend_from_slice(&[0x20; 12]);
    out.extend_from_slice(&[0xFF, 0x00, (ICON.0 / 8) as u8, ICON.1 as u8]);
    out.extend_from_slice(&[0x20; 12]);
    // The count is one byte and the list has a fixed space.
    let threads = &design.threads[..design.threads.len().min(255)];
    out.push((threads.len() - 1) as u8);
    out.extend(threads.iter().map(|&t| pec_thread(t)));
    out.resize(start + 512, 0x20);

    // Stitch section. Its length counts its own 16 bytes of header.
    let stitches = pec_stitches(design);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&((stitches.len() as u32 + 16).to_le_bytes()[..3]));
    out.extend_from_slice(&[0x31, 0xFF, 0xF0]);
    for v in [(x1 - x0) as u16, (y1 - y0) as u16, 0x1E0, 0x1B0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend(stitches);

    out.extend(icon(design, bounds, None));
    for k in 0..threads.len() {
        out.extend(icon(design, bounds, Some(k)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read a DST record back into a move, +y down.
    fn undo_dst(b: &[u8]) -> (i32, i32) {
        let axis = |bits: [(usize, u8, u8); 5]| {
            bits.iter().enumerate().fold(0, |v, (i, &(byte, p, m))| {
                let d = i32::from(b[byte] & p != 0) - i32::from(b[byte] & m != 0);
                v + d * 3i32.pow(i as u32)
            })
        };
        (axis(DST_X), -axis(DST_Y))
    }

    fn sample() -> Compiled {
        let p = crate::Project::from_json(
            r##"{"version":1,"hoop":"110x110","settings":{"trim_jumps":true},"objects":[
            {"geometry":{"type":"rect","x":-45,"y":-30,"width":10,"height":8},
             "stitch":{"type":"fill"},"color":"#ff0000"},
            {"geometry":{"type":"rect","x":30,"y":20,"width":12,"height":9},
             "stitch":{"type":"running"},"color":"#0000ff"},
            {"geometry":{"type":"rect","x":-30,"y":20,"width":12,"height":9},
             "stitch":{"type":"running"},"color":"#0000ff"}]}"##,
        )
        .unwrap();
        crate::compile(&p).unwrap()
    }

    /// Where every stitch of a design lands.
    fn landings(d: &Design) -> Vec<(i32, i32)> {
        d.ops
            .iter()
            .filter_map(|o| match *o {
                Op::Stitch { x, y } => Some((x, y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_dst_move_survives_the_round_trip() {
        for dx in -121..=121 {
            for dy in [-121, -80, -41, -1, 0, 2, 40, 121] {
                let mut b = Vec::new();
                dst_record(&mut b, dx, dy, 0);
                assert_eq!(undo_dst(&b), (dx, dy));
                assert_eq!(b[2] & 0xC3, 0x03);
            }
        }
    }

    #[test]
    fn a_dst_file_sews_the_same_stitches() {
        let c = sample();
        let bytes = c.to_bytes(Format::Dst, "Two parts é").unwrap();
        assert!(bytes.starts_with(b"LA:Two parts _     \r"));
        assert_eq!(&bytes[bytes.len() - 3..], &[0, 0, 0xF3]);
        let (mut at, mut seen, mut stops) = ((0, 0), Vec::new(), 0);
        for r in bytes[512..].chunks(3) {
            match r[2] & 0xC3 {
                0xC3 => stops += 1,
                kind => {
                    let d = undo_dst(r);
                    at = (at.0 + d.0, at.1 + d.1);
                    if kind == 0x03 {
                        seen.push(at);
                    }
                }
            }
        }
        // Long stitches are split, so every original landing is there in order.
        let mut it = seen.iter();
        assert!(landings(&c.design).iter().all(|p| it.any(|q| q == p)));
        assert_eq!(
            stops,
            c.design.color_changes() + 1,
            "stops plus the end record"
        );
    }

    #[test]
    fn a_pes_file_sews_the_same_stitches() {
        let c = sample();
        let bytes = c.to_bytes(Format::Pes, "x").unwrap();
        assert!(bytes.starts_with(b"#PES0001"));
        let pec = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(bytes[pec + 48] as usize + 1, c.design.threads.len());
        assert_eq!(bytes[pec + 49], 5, "red is thread 5 of the chart");
        let mut i = pec + 512 + 16;
        let (mut at, mut seen, mut changes) = ((0, 0), Vec::new(), 0);
        while bytes[i] != 0xFF {
            if bytes[i] == 0xFE {
                changes += 1;
                i += 3;
                continue;
            }
            let mut d = [0; 2];
            let mut jump = false;
            for v in &mut d {
                if bytes[i] & 0x80 != 0 {
                    let raw = i32::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
                    jump |= raw & 0x3000 != 0;
                    *v = ((raw & 0xFFF) ^ 0x800) - 0x800;
                    i += 2;
                } else {
                    *v = (i32::from(bytes[i]) ^ 0x40) - 0x40;
                    i += 1;
                }
            }
            at = (at.0 + d[0], at.1 + d[1]);
            if !jump {
                seen.push(at);
            }
        }
        assert_eq!(seen, landings(&c.design));
        assert_eq!(changes, c.design.color_changes());
        let icons = 228 * (c.design.threads.len() + 1);
        assert_eq!(bytes.len(), i + 1 + icons);
    }

    #[test]
    fn the_file_name_picks_the_format() {
        let of = |s: &str| Format::of(std::path::Path::new(s));
        assert_eq!(of("a/b.DST"), Some(Format::Dst));
        assert_eq!(of("b.pes"), Some(Format::Pes));
        assert_eq!(of("b.txt"), None);
    }
}
