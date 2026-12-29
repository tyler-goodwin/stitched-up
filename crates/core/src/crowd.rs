//! Needle holes piled into one spot: finding them, and leaving some out.
//!
//! Where satin strokes meet, or on the inside of a tight turn, many needle drops can land within
//! a fraction of a millimetre. Each one cuts the threads already there, so the spot frays, puckers
//! or breaks the thread.

use crate::generate::Pt;
use std::collections::HashMap;

/// Points bucketed on a grid of `radius` cells, for "how many are near here".
struct Grid {
    radius: f64,
    cells: HashMap<(i64, i64), Vec<Pt>>,
}

impl Grid {
    fn new(radius: f64) -> Grid {
        Grid {
            radius,
            cells: HashMap::new(),
        }
    }

    fn key(&self, p: Pt) -> (i64, i64) {
        (
            (p[0] / self.radius).floor() as i64,
            (p[1] / self.radius).floor() as i64,
        )
    }

    fn add(&mut self, p: Pt) {
        let k = self.key(p);
        self.cells.entry(k).or_default().push(p);
    }

    /// How many points lie within `radius` of `p`.
    fn near(&self, p: Pt) -> usize {
        let (i, j) = self.key(p);
        let r2 = self.radius * self.radius;
        (i - 1..=i + 1)
            .flat_map(|a| (j - 1..=j + 1).map(move |b| (a, b)))
            .filter_map(|k| self.cells.get(&k))
            .flatten()
            .filter(|q| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) <= r2)
            .count()
    }
}

/// Leave out needle drops that would land within `radius` (mm) of `max` or more drops already
/// sewn in `runs`, so no spot is pierced more than `max` times. Each run keeps its first and last
/// point, so the way between runs is unchanged.
pub fn thin(runs: Vec<Vec<Pt>>, radius: f64, max: usize) -> Vec<Vec<Pt>> {
    let mut grid = Grid::new(radius);
    runs.into_iter()
        .map(|run| {
            let last = run.len().saturating_sub(1);
            let mut out = Vec::with_capacity(run.len());
            for (i, p) in run.into_iter().enumerate() {
                if i == 0 || i == last || grid.near(p) < max {
                    grid.add(p);
                    out.push(p);
                }
            }
            out
        })
        .collect()
}

/// How many places have more than `max` needle drops within `radius` (mm) of one of them. Drops
/// counted in one place are not counted again in another.
pub fn crowded_spots(points: &[Pt], radius: f64, max: usize) -> usize {
    let mut grid = Grid::new(radius);
    for &p in points {
        grid.add(p);
    }
    let mut spots = Grid::new(radius * 2.0);
    let mut count = 0;
    for &p in points {
        if grid.near(p) > max && spots.near(p) == 0 {
            spots.add(p);
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fan: every other point at the center, as satin stitches converging on one spot.
    fn fan(n: usize) -> Vec<Pt> {
        (0..n)
            .map(|i| {
                if i % 2 == 0 {
                    [0.0, 0.0]
                } else {
                    let a = i as f64 * 0.2;
                    [3.0 * a.cos(), 3.0 * a.sin()]
                }
            })
            .collect()
    }

    #[test]
    fn a_fan_is_found_and_thinned_but_ordinary_spacing_is_left_alone() {
        let f = fan(20);
        assert_eq!(crowded_spots(&f, 0.3, 5), 1);
        let thinned = thin(vec![f.clone()], 0.3, 3);
        let at_center = thinned[0].iter().filter(|p| p[0].hypot(p[1]) < 0.3).count();
        assert_eq!(at_center, 3);
        assert_eq!(thinned[0].first(), f.first());
        assert_eq!(thinned[0].last(), f.last());
        // A satin column: two edges 2 mm apart, 0.4 mm between holes. Nothing changes.
        let column: Vec<Pt> = (0..50)
            .map(|i| [i as f64 * 0.2, if i % 2 == 0 { 0.0 } else { 2.0 }])
            .collect();
        assert_eq!(crowded_spots(&column, 0.3, 5), 0);
        assert_eq!(thin(vec![column.clone()], 0.3, 3)[0], column);
    }

    #[test]
    fn crowding_counts_across_runs() {
        let runs = vec![fan(8), fan(8)];
        let all: Vec<Pt> = runs.iter().flatten().copied().collect();
        assert_eq!(crowded_spots(&all, 0.3, 5), 1);
        let thinned = thin(runs, 0.3, 3);
        let total = thinned
            .iter()
            .flatten()
            .filter(|p| p[0].hypot(p[1]) < 0.3)
            .count();
        // Each run keeps its first point, which is at the center.
        assert!(total <= 4, "{total}");
    }
}
