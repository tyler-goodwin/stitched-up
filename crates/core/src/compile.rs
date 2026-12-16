//! Turns stitch runs into a machine-level [`jef::Design`].

use crate::generate::{Pt, plan};
use crate::{Error, Project};
use jef::{Design, Op};

#[derive(Debug, Clone)]
pub struct Stats {
    pub stitches: usize,
    pub jumps: usize,
    pub trims: usize,
    pub color_changes: usize,
    pub width_mm: f64,
    pub height_mm: f64,
}

#[derive(Debug, Clone)]
pub struct Compiled {
    pub design: Design,
    pub hoop: jef::Hoop,
    pub stats: Stats,
    /// Things worth telling the user that do not stop the file being written.
    pub warnings: Vec<String>,
}

impl Compiled {
    /// Serialize to JEF bytes. `date` is `YYYYMMDDHHMMSS`; `None` uses the current time.
    pub fn to_jef(&self, date: Option<String>) -> Result<Vec<u8>, Error> {
        Ok(jef::write(
            &self.design,
            &jef::WriteOptions {
                hoop: self.hoop,
                date,
            },
        )?)
    }
}

/// Machine units per millimetre.
const UNITS: f64 = 10.0;

fn to_units(p: Pt) -> (i32, i32) {
    ((p[0] * UNITS).round() as i32, (p[1] * UNITS).round() as i32)
}

/// Length of the forward stroke of a lock stitch, in machine units (0.8 mm).
const LOCK_UNITS: f64 = 8.0;
/// Segments shorter than this (0.3 mm) are too small to lock into.
const MIN_LOCK_SEGMENT: f64 = 3.0;

/// A tie stitch at `from`: sew a short way toward `toward` and come back. Does nothing if the
/// neighbouring segment is too short to take it.
fn lock(ops: &mut Vec<Op>, from: (i32, i32), toward: (i32, i32)) {
    let (dx, dy) = ((toward.0 - from.0) as f64, (toward.1 - from.1) as f64);
    let len = dx.hypot(dy);
    if len < MIN_LOCK_SEGMENT {
        return;
    }
    let k = LOCK_UNITS.min(len / 2.0) / len;
    ops.push(Op::Stitch {
        x: from.0 + (dx * k).round() as i32,
        y: from.1 + (dy * k).round() as i32,
    });
    ops.push(Op::Stitch {
        x: from.0,
        y: from.1,
    });
}

pub fn compile(project: &Project) -> Result<Compiled, Error> {
    let blocks = plan(project)?;
    let trim_len = project.settings.trim_threshold_mm * UNITS;
    let locks = project.settings.lock_stitches;

    let mut ops: Vec<Op> = Vec::new();
    let mut threads = Vec::new();
    let mut at = (0, 0);
    // The point sewn just before `at`, used to aim a tie-off along the stitching.
    let mut before: Option<(i32, i32)> = None;
    // The run that ended at `at` already got its tie-off.
    let mut tied_off = false;
    // The next run must start with a tie-in, because a trim cut the thread.
    let mut after_trim = false;

    for (i, block) in blocks.iter().enumerate() {
        if i > 0 {
            ops.push(Op::ColorChange);
        }
        threads.push(block.color);
        for run in &block.runs {
            let mut pts: Vec<(i32, i32)> = run.pts.iter().map(|&p| to_units(p)).collect();
            pts.dedup();
            let Some(&start) = pts.first() else { continue };

            let jumped = start != at;
            if jumped {
                let d = ((start.0 - at.0) as f64).hypot((start.1 - at.1) as f64);
                if project.settings.trim_jumps
                    && d > trim_len
                    && matches!(ops.last(), Some(Op::Stitch { .. }))
                {
                    if locks && !tied_off {
                        if let Some(prev) = before {
                            lock(&mut ops, at, prev);
                        }
                    }
                    ops.push(Op::Trim);
                    after_trim = true;
                }
                ops.push(Op::Jump {
                    x: start.0,
                    y: start.1,
                });
            }
            // After a jump (or a color change) the needle hasn't sewn anything yet:
            // drop it at the start so the first real stitch has an anchor.
            if jumped || !matches!(ops.last(), Some(Op::Stitch { .. })) {
                ops.push(Op::Stitch {
                    x: start.0,
                    y: start.1,
                });
            }
            if locks && (run.lock_start || after_trim) {
                if let Some(&next) = pts.get(1) {
                    lock(&mut ops, start, next);
                }
            }
            after_trim = false;
            for &(x, y) in &pts[1..] {
                ops.push(Op::Stitch { x, y });
            }
            at = *pts.last().unwrap();
            before = pts.len().checked_sub(2).map(|k| pts[k]);
            tied_off = false;
            if locks && run.lock_end {
                if let Some(prev) = before {
                    lock(&mut ops, at, prev);
                    tied_off = true;
                }
            }
        }
    }

    let design = Design { threads, ops };
    let (min_x, min_y, max_x, max_y) = design.bounds().ok_or(Error::Empty)?;
    if design.stitch_count() == 0 {
        return Err(Error::Empty);
    }

    let hoop: jef::Hoop = project.hoop.into();
    let (hw, hh) = hoop.size_mm();
    let mut warnings = Vec::new();
    let (w, h) = (
        (max_x - min_x) as f64 / UNITS,
        (max_y - min_y) as f64 / UNITS,
    );
    let outside = [min_x, max_x]
        .iter()
        .any(|&x| (x as f64).abs() > hw * UNITS / 2.0)
        || [min_y, max_y]
            .iter()
            .any(|&y| (y as f64).abs() > hh * UNITS / 2.0);
    if outside {
        warnings.push(format!(
            "design ({w:.1} x {h:.1} mm, spanning x {:.1}..{:.1}, y {:.1}..{:.1}) does not fit the {hw}x{hh} mm hoop centered on the origin",
            min_x as f64 / UNITS, max_x as f64 / UNITS, min_y as f64 / UNITS, max_y as f64 / UNITS
        ));
    }
    let stats = Stats {
        stitches: design.stitch_count(),
        jumps: design
            .ops
            .iter()
            .filter(|o| matches!(o, Op::Jump { .. }))
            .count(),
        trims: design.ops.iter().filter(|o| matches!(o, Op::Trim)).count(),
        color_changes: design.color_changes(),
        width_mm: w,
        height_mm: h,
    };
    Ok(Compiled {
        design,
        hoop,
        stats,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const EXAMPLE: &str = include_str!("../../../examples/hello.json");

    #[test]
    fn example_compiles_and_survives_a_jef_round_trip() {
        let project = Project::from_json(EXAMPLE).unwrap();
        let compiled = compile(&project).unwrap();
        assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
        assert!(compiled.stats.stitches > 500);
        assert!(compiled.stats.color_changes >= 2);

        let bytes = compiled.to_jef(Some("20260101000000".into())).unwrap();
        let back = jef::read(&bytes).unwrap();
        assert_eq!(back.design.threads, compiled.design.threads);
        assert_eq!(back.design.stitch_count(), compiled.design.stitch_count());
        assert_eq!(back.design.color_changes(), compiled.design.color_changes());
        assert_eq!(back.design.bounds(), compiled.design.bounds());
        assert_eq!(back.hoop(), Some(compiled.hoop));
    }

    fn one(geometry: &str, stitch: &str, hoop: &str) -> Project {
        Project::from_json(&format!(
            r##"{{"hoop":"{hoop}","objects":[{{"geometry":{geometry},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap()
    }

    #[test]
    fn same_color_neighbours_share_a_block() {
        let p = Project::from_json(
            r##"{"objects":[
              {"geometry":{"type":"rect","x":0,"y":0,"width":5,"height":5},"stitch":{"type":"running"},"color":"#ff0000"},
              {"geometry":{"type":"rect","x":10,"y":0,"width":5,"height":5},"stitch":{"type":"running"},"color":{"jef":10}}
            ]}"##,
        )
        .unwrap();
        let c = compile(&p).unwrap();
        assert_eq!(c.stats.color_changes, 0);
        assert_eq!(c.design.threads, vec![10]);
    }

    #[test]
    fn warns_when_outside_the_hoop() {
        let p = one(
            r#"{"type":"rect","x":-40,"y":-5,"width":80,"height":10}"#,
            r#"{"type":"running"}"#,
            "50x50",
        );
        let c = compile(&p).unwrap();
        assert_eq!(c.warnings.len(), 1);
        assert!(c.warnings[0].contains("50x50"));
    }

    #[test]
    fn rejects_bad_parameters() {
        let p = one(
            r#"{"type":"rect","x":0,"y":0,"width":5,"height":5}"#,
            r#"{"type":"fill","density_mm":0}"#,
            "110x110",
        );
        assert!(matches!(compile(&p), Err(Error::Invalid(_))));
        let p = one(
            r#"{"type":"polyline","points":[[0,0]]}"#,
            r#"{"type":"running"}"#,
            "110x110",
        );
        assert!(matches!(compile(&p), Err(Error::Invalid(_))));
    }

    fn lock_project(lock: bool) -> Project {
        Project::from_json(&format!(
            r##"{{"settings":{{"lock_stitches":{lock}}},"objects":[
              {{"geometry":{{"type":"polyline","points":[[0,0],[10,0]]}},"stitch":{{"type":"running","length_mm":5}},"color":"#000000"}}]}}"##
        ))
        .unwrap()
    }

    #[test]
    fn lock_stitches_tie_in_and_tie_off() {
        let off = compile(&lock_project(false)).unwrap().design.ops;
        let on = compile(&lock_project(true)).unwrap().design.ops;
        // Without locks: anchor at 0, then 50 and 100 (5 mm stitches over 10 mm).
        let xs = |ops: &[Op]| -> Vec<(i32, i32)> {
            ops.iter()
                .filter_map(|o| match *o {
                    Op::Stitch { x, y } => Some((x, y)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(xs(&off), vec![(0, 0), (50, 0), (100, 0)]);
        // With locks: tie-in 0 -> 8 -> 0 at the start, tie-off 100 -> 92 -> 100 at the end.
        assert_eq!(
            xs(&on),
            vec![(0, 0), (8, 0), (0, 0), (50, 0), (100, 0), (92, 0), (100, 0)]
        );
    }

    #[test]
    fn locks_surround_a_trim() {
        let json = r##"{"settings":{"trim_jumps":true},"objects":[
          {"geometry":{"type":"polyline","points":[[0,0],[10,0]]},"stitch":{"type":"running"},"color":"#000000"},
          {"geometry":{"type":"polyline","points":[[30,0],[40,0]]},"stitch":{"type":"running"},"color":"#000000"}]}"##;
        let ops = compile(&Project::from_json(json).unwrap())
            .unwrap()
            .design
            .ops;
        let trim = ops.iter().position(|o| *o == Op::Trim).expect("a trim");
        // The thread end before the trim was tied off by the first object's own tie-off
        // (not doubled up), and the second object starts with a tie-in.
        assert_eq!(ops[trim - 1], Op::Stitch { x: 100, y: 0 });
        assert_eq!(ops[trim - 2], Op::Stitch { x: 92, y: 0 });
        assert_eq!(ops[trim + 1], Op::Jump { x: 300, y: 0 });
        assert_eq!(ops[trim + 2], Op::Stitch { x: 300, y: 0 });
        assert_eq!(ops[trim + 3], Op::Stitch { x: 308, y: 0 });
        assert_eq!(ops[trim + 4], Op::Stitch { x: 300, y: 0 });
    }

    #[test]
    fn trims_are_opt_in() {
        let json = |trim: bool| {
            format!(
                r##"{{"settings":{{"trim_jumps":{trim}}},"objects":[
                  {{"geometry":{{"type":"rect","x":0,"y":0,"width":5,"height":5}},"stitch":{{"type":"running"}},"color":"#000000"}},
                  {{"geometry":{{"type":"rect","x":30,"y":0,"width":5,"height":5}},"stitch":{{"type":"running"}},"color":"#000000"}}]}}"##
            )
        };
        assert_eq!(
            compile(&Project::from_json(&json(false)).unwrap())
                .unwrap()
                .stats
                .trims,
            0
        );
        assert_eq!(
            compile(&Project::from_json(&json(true)).unwrap())
                .unwrap()
                .stats
                .trims,
            1
        );
    }
}
