//! Thread charts: which thread of another brand is closest to each Janome color.
//!
//! The design itself always uses Janome numbers. A chart only translates them into a shopping
//! list for someone sewing with other thread. One chart (the 64 colors of Brother machines) is
//! built in; others are loaded from a file and kept in the project.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub name: String,
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thread {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub rgb: [u8; 3],
}

impl Thread {
    /// "Wine Red (215)", or whichever of the two there is.
    pub fn label(&self) -> String {
        match (self.name.is_empty(), self.code.is_empty()) {
            (false, false) => format!("{} ({})", self.name, self.code),
            (false, true) => self.name.clone(),
            (true, false) => self.code.clone(),
            (true, true) => {
                let [r, g, b] = self.rgb;
                format!("#{r:02x}{g:02x}{b:02x}")
            }
        }
    }
}

fn split(rgb: u32) -> [u8; 3] {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

/// How different two `0xRRGGBB` colors look ("redmean"; only good for comparing).
pub fn distance(a: u32, b: u32) -> i64 {
    let (a, b) = (split(a).map(i64::from), split(b).map(i64::from));
    let (dr, dg, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    let rm = (a[0] + b[0]) / 2;
    (512 + rm) * dr * dr + 1024 * dg * dg + (767 - rm) * db * db
}

impl Chart {
    /// The built-in Brother chart, as used in PES files.
    pub fn brother() -> Chart {
        Chart {
            name: "Brother".into(),
            threads: crate::pec_threads::PEC_THREADS
                .iter()
                .enumerate()
                .map(|(i, &(rgb, name))| Thread {
                    code: (i + 1).to_string(),
                    name: name.into(),
                    rgb: split(rgb),
                })
                .collect(),
        }
    }

    pub fn nearest(&self, rgb: u32) -> Option<&Thread> {
        self.threads.iter().min_by_key(|t| {
            let [r, g, b] = t.rgb.map(u32::from);
            distance(rgb, r << 16 | g << 8 | b)
        })
    }

    /// Read a chart file: a GIMP palette (`.gpl`), or a table with one thread per line, its cells
    /// separated by commas, semicolons or tabs. A line needs a color, either `#rrggbb` or three
    /// cells of 0 to 255; of the other cells the first with a digit is the number and the rest are
    /// the name. Lines without a color (headings) are skipped.
    pub fn parse(name: &str, text: &str) -> Result<Chart, String> {
        let gimp = text.trim_start().starts_with("GIMP Palette");
        let threads: Vec<Thread> = text
            .lines()
            .filter_map(|l| if gimp { gimp_line(l) } else { table_line(l) })
            .collect();
        if threads.is_empty() {
            return Err(
                "no threads found (each line needs a color such as #c81e1e, or R,G,B)".into(),
            );
        }
        Ok(Chart {
            name: name.into(),
            threads,
        })
    }
}

fn gimp_line(line: &str) -> Option<Thread> {
    let mut words = line.split_whitespace();
    let mut channel = || words.next()?.parse::<u8>().ok();
    let rgb = [channel()?, channel()?, channel()?];
    let mut rest: Vec<&str> = words.collect();
    // Thread palettes put the number last: "Wine Red 215".
    let code = match rest.last() {
        Some(w) if w.contains(|c: char| c.is_ascii_digit()) => rest.pop().unwrap_or(""),
        _ => "",
    };
    Some(Thread {
        code: code.into(),
        name: rest.join(" "),
        rgb,
    })
}

fn table_line(line: &str) -> Option<Thread> {
    let mut cells: Vec<&str> = line
        .split([',', ';', '\t'])
        .map(|c| c.trim().trim_matches('"').trim())
        .collect();
    let hex = |c: &str| {
        let h = c.strip_prefix('#').filter(|h| h.len() == 6)?;
        u32::from_str_radix(h, 16).ok().map(split)
    };
    let rgb = if let Some(i) = cells.iter().position(|c| hex(c).is_some()) {
        hex(cells.remove(i))?
    } else {
        // Three numbers in a row; the last such place, as a thread number may come first.
        let byte = |c: &str| c.parse::<u8>().ok();
        let i = (0..cells.len().checked_sub(2)?)
            .rev()
            .find(|&i| cells[i..i + 3].iter().all(|c| byte(c).is_some()))?;
        let v: Vec<u8> = cells.drain(i..i + 3).filter_map(byte).collect();
        [v[0], v[1], v[2]]
    };
    let code = cells
        .iter()
        .position(|c| c.contains(|c: char| c.is_ascii_digit()))
        .map_or("", |i| cells.remove(i));
    cells.retain(|c| !c.is_empty());
    Some(Thread {
        code: code.into(),
        name: cells.join(" "),
        rgb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_with_hex_or_rgb_cells_are_read() {
        let c = Chart::parse(
            "Mine",
            "Number,Name,Color\n1147,\"Christmas Red\",#C8102E\n1000;Black;0;0;0\n\nnonsense\n",
        )
        .unwrap();
        assert_eq!(c.threads.len(), 2);
        assert_eq!(c.threads[0].label(), "Christmas Red (1147)");
        assert_eq!(c.threads[0].rgb, [0xC8, 0x10, 0x2E]);
        assert_eq!(
            (c.threads[1].code.as_str(), c.threads[1].rgb),
            ("1000", [0; 3])
        );
    }

    #[test]
    fn gimp_palettes_are_read() {
        let text = "GIMP Palette\nName: x\n#\n200 16 46\tPoppy Red 1037\n0 0 0 Black\n";
        let c = Chart::parse("g", text).unwrap();
        assert_eq!(c.threads[0].label(), "Poppy Red (1037)");
        assert_eq!(c.threads[1].label(), "Black");
        assert!(Chart::parse("g", "hello").is_err());
    }

    #[test]
    fn the_nearest_thread_is_found() {
        let b = Chart::brother();
        assert_eq!(b.threads.len(), 64);
        assert_eq!(b.nearest(0x000000).unwrap().name, "Black");
        assert_eq!(b.nearest(0xFF1010).unwrap().name, "Red");
    }
}
