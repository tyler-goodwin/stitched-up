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

pub fn compile(project: &Project) -> Result<Compiled, Error> {
    let blocks = plan(project)?;
    let trim_len = project.settings.trim_threshold_mm * UNITS;

    let mut ops: Vec<Op> = Vec::new();
    let mut threads = Vec::new();
    let mut at = (0, 0);

    for (i, block) in blocks.iter().enumerate() {
        if i > 0 {
            ops.push(Op::ColorChange);
        }
        threads.push(block.color);
        for run in &block.runs {
            let mut pts: Vec<(i32, i32)> = run.iter().map(|&p| to_units(p)).collect();
            pts.dedup();
            let Some(&start) = pts.first() else { continue };

            let jumped = start != at;
            if jumped {
                let d = ((start.0 - at.0) as f64).hypot((start.1 - at.1) as f64);
                if project.settings.trim_jumps
                    && d > trim_len
                    && matches!(ops.last(), Some(Op::Stitch { .. }))
                {
                    ops.push(Op::Trim);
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
            for &(x, y) in &pts[1..] {
                ops.push(Op::Stitch { x, y });
            }
            at = *pts.last().unwrap();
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
