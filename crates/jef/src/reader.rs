use crate::palette::PALETTE_LEN;
use crate::{Design, Error, Hoop, Op};

/// A parsed JEF file.
#[derive(Debug, Clone)]
pub struct Jef {
    pub design: Design,
    /// `YYYYMMDDHHMMSS` creation stamp from the header (lossy if malformed).
    pub date: String,
    /// Raw hoop code from the header; see [`Hoop::from_code`].
    pub hoop_code: i32,
}

impl Jef {
    pub fn hoop(&self) -> Option<Hoop> {
        Hoop::from_code(self.hoop_code)
    }
}

fn int(bytes: &[u8], at: usize) -> Result<i32, Error> {
    bytes
        .get(at..at + 4)
        .map(|b| i32::from_le_bytes(b.try_into().unwrap()))
        .ok_or(Error::Truncated)
}

/// Parse JEF bytes. Runs of zero-length jumps become a single [`Op::Trim`].
pub fn read(bytes: &[u8]) -> Result<Jef, Error> {
    let offset = int(bytes, 0)?;
    let color_count = int(bytes, 24)?;
    let hoop_code = int(bytes, 32)?;
    let date = String::from_utf8_lossy(bytes.get(8..22).ok_or(Error::Truncated)?).into_owned();
    if !(1..=1000).contains(&color_count) {
        return Err(Error::Invalid("implausible color count"));
    }
    let offset = usize::try_from(offset).map_err(|_| Error::Invalid("negative stitch offset"))?;
    if offset > bytes.len() {
        return Err(Error::Truncated);
    }

    let threads = (0..color_count as usize)
        .map(|i| {
            // Index 0 marks a machine stop rather than a thread; keep it as 0.
            int(bytes, 0x74 + i * 4).map(|v| (v.unsigned_abs() as usize % (PALETTE_LEN + 1)) as u8)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut ops = Vec::new();
    let (mut x, mut y) = (0i32, 0i32);
    let mut i = offset;
    while i + 2 <= bytes.len() {
        let (a, b) = (bytes[i], bytes[i + 1]);
        if a != 0x80 {
            x += a as i8 as i32;
            y -= b as i8 as i32;
            ops.push(Op::Stitch { x, y });
            i += 2;
            continue;
        }
        if b == 0x10 {
            break;
        }
        let rest = bytes.get(i + 2..i + 4).ok_or(Error::Truncated)?;
        match b {
            0x01 => ops.push(Op::ColorChange),
            0x02 => {
                let (dx, dy) = (rest[0] as i8 as i32, rest[1] as i8 as i32);
                if (dx, dy) == (0, 0) {
                    if ops.last() != Some(&Op::Trim) {
                        ops.push(Op::Trim);
                    }
                } else {
                    x += dx;
                    y -= dy;
                    ops.push(Op::Jump { x, y });
                }
            }
            _ => return Err(Error::Invalid("unknown control code")),
        }
        i += 4;
    }

    Ok(Jef {
        design: Design { threads, ops },
        date,
        hoop_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{WriteOptions, write};

    fn sample() -> Design {
        Design {
            threads: vec![10, 12],
            ops: vec![
                Op::Jump { x: -50, y: 30 },
                Op::Stitch { x: -50, y: 30 },
                Op::Stitch { x: 40, y: 30 },
                Op::Stitch { x: 40, y: -25 },
                Op::Trim,
                Op::Jump { x: 0, y: 0 },
                Op::ColorChange,
                Op::Jump { x: 10, y: 10 },
                Op::Stitch { x: 10, y: 10 },
                Op::Stitch { x: 12, y: -7 },
            ],
        }
    }

    fn opts() -> WriteOptions {
        WriteOptions {
            hoop: Hoop::H50x50,
            date: Some("20260102030405".into()),
        }
    }

    #[test]
    fn round_trip() {
        let design = sample();
        let bytes = write(&design, &opts()).unwrap();
        let jef = read(&bytes).unwrap();
        assert_eq!(jef.design, design);
        assert_eq!(jef.date, "20260102030405");
        assert_eq!(jef.hoop(), Some(Hoop::H50x50));
    }

    #[test]
    fn header_layout() {
        let design = sample();
        let bytes = write(&design, &opts()).unwrap();
        assert_eq!(int(&bytes, 0).unwrap(), 0x74 + 2 * 8); // stitch data offset
        assert_eq!(int(&bytes, 24).unwrap(), 2); // colors
        assert_eq!(&bytes[0x74..0x74 + 4], &10i32.to_le_bytes());
        // Every record is 2 bytes; the count in the header includes the END record.
        let off = int(&bytes, 0).unwrap() as usize;
        assert_eq!(int(&bytes, 28).unwrap() as usize, (bytes.len() - off) / 2);
        assert_eq!(&bytes[bytes.len() - 2..], &[0x80, 0x10]);
    }

    #[test]
    fn y_axis_is_flipped_on_disk() {
        let design = Design {
            threads: vec![1],
            ops: vec![Op::Stitch { x: 0, y: 0 }, Op::Stitch { x: 3, y: 5 }],
        };
        let bytes = write(&design, &opts()).unwrap();
        let off = int(&bytes, 0).unwrap() as usize;
        assert_eq!(&bytes[off..off + 4], &[0, 0, 3, (-5i8) as u8]);
    }

    #[test]
    fn long_moves_survive() {
        let design = Design {
            threads: vec![1],
            ops: vec![Op::Jump { x: 900, y: -400 }, Op::Stitch { x: -700, y: 650 }],
        };
        let jef = read(&write(&design, &opts()).unwrap()).unwrap();
        let last = jef.design.ops.last().copied();
        assert_eq!(last, Some(Op::Stitch { x: -700, y: 650 }));
    }

    #[test]
    fn rejects_bad_input() {
        let mut d = sample();
        d.threads.pop();
        assert!(matches!(
            write(&d, &opts()),
            Err(Error::ThreadMismatch { .. })
        ));
        let mut d = sample();
        d.threads[0] = 200;
        assert!(matches!(write(&d, &opts()), Err(Error::BadThread(200))));
        assert!(matches!(
            write(
                &Design {
                    threads: vec![1],
                    ops: vec![]
                },
                &opts()
            ),
            Err(Error::Empty)
        ));
        assert!(matches!(read(&[1, 2, 3]), Err(Error::Truncated)));
    }

    #[test]
    fn out_of_hoop_clearance_is_minus_one() {
        let design = Design {
            threads: vec![1],
            ops: vec![Op::Stitch { x: -400, y: 0 }, Op::Stitch { x: 400, y: 0 }],
        };
        let bytes = write(&design, &opts()).unwrap();
        // 50x50 hoop slot starts after 110x110: 52 + 16 = 68.
        assert_eq!(int(&bytes, 68).unwrap(), -1);
        // The 110x110 slot fits: 550 - 400.
        assert_eq!(int(&bytes, 52).unwrap(), 150);
    }
}
