//! Decorative lines and fills: bean, chain and motif stitches, motif fills, and spirals.

use crate::model::Motif;

type Pt = [f64; 2];

fn dist(a: Pt, b: Pt) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn lerp(a: Pt, b: Pt, t: f64) -> Pt {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// A motif as a path from (0, 0) to (1, 0) in units of its size.
fn unit_motif(m: Motif) -> Vec<Pt> {
    match m {
        Motif::Diamond => vec![
            [0.0, 0.0],
            [0.5, -0.4],
            [1.0, 0.0],
            [0.5, 0.4],
            [0.0, 0.0],
            [0.5, -0.4],
            [1.0, 0.0],
        ],
        Motif::Wave => (0..=12)
            .map(|k| {
                let t = k as f64 / 12.0;
                [t, -0.3 * (t * std::f64::consts::TAU).sin()]
            })
            .collect(),
        Motif::Zigzag => vec![[0.0, 0.0], [0.25, -0.35], [0.75, 0.35], [1.0, 0.0]],
        Motif::Leaf => {
            let side = |k: usize, s: f64| {
                let t = k as f64 / 6.0;
                [t, s * 0.28 * (t * std::f64::consts::PI).sin()]
            };
            let mut p: Vec<Pt> = (0..=6).map(|k| side(k, -1.0)).collect();
            p.extend((0..6).rev().map(|k| side(k, 1.0)));
            p.extend([[0.33, 0.0], [0.67, 0.0], [1.0, 0.0]]);
            p
        }
        Motif::Star => {
            let mut p = vec![[0.0, 0.0], [0.5, 0.0]];
            for k in 0..6 {
                let a = (30.0 + 60.0 * k as f64).to_radians();
                p.push([0.5 + 0.35 * a.cos(), 0.35 * a.sin()]);
                p.push([0.5, 0.0]);
            }
            p.push([1.0, 0.0]);
            p
        }
    }
}

/// Every stitch sewn forward, back and forward again.
pub fn bean(line: &[Pt]) -> Vec<Pt> {
    let mut out: Vec<Pt> = line.first().copied().into_iter().collect();
    for w in line.windows(2) {
        out.extend([w[1], w[0], w[1]]);
    }
    out
}

/// Two bowed passes along the stitches of `line`, out on one side and back on the other, so they
/// enclose a row of loops. Ends where it starts.
pub fn chain(line: &[Pt]) -> Vec<Pt> {
    let bow = |a: Pt, b: Pt, side: f64| {
        let m = lerp(a, b, 0.5);
        let k = 0.3 * side;
        [m[0] - (b[1] - a[1]) * k, m[1] + (b[0] - a[0]) * k]
    };
    let mut out: Vec<Pt> = line.first().copied().into_iter().collect();
    for w in line.windows(2) {
        out.extend([bow(w[0], w[1], 1.0), w[1]]);
    }
    for w in line.windows(2).rev() {
        out.extend([bow(w[0], w[1], -1.0), w[0]]);
    }
    out
}

/// `motif` repeated along `path`, its size adjusted so a whole number fit.
pub fn motif_line(path: &[Pt], motif: Motif, size: f64) -> Vec<Pt> {
    let mut cum = vec![0.0];
    for w in path.windows(2) {
        cum.push(cum[cum.len() - 1] + dist(w[0], w[1]));
    }
    let total = cum[cum.len() - 1];
    if path.len() < 2 || !(total > 0.0) {
        return path.to_vec();
    }
    let at = |d: f64| {
        let d = d.clamp(0.0, total);
        let k = cum.partition_point(|&c| c < d).clamp(1, path.len() - 1);
        lerp(
            path[k - 1],
            path[k],
            (d - cum[k - 1]) / (cum[k] - cum[k - 1]).max(1e-12),
        )
    };
    let n = (total / size).round().max(1.0) as usize;
    let s = total / n as f64;
    let shape = unit_motif(motif);
    let mut out: Vec<Pt> = Vec::new();
    for k in 0..n {
        for u in &shape {
            let d = (k as f64 + u[0]) * s;
            let (a, b) = (at(d - 0.3), at(d + 0.3));
            let l = dist(a, b).max(1e-9);
            let (tx, ty) = ((b[0] - a[0]) / l, (b[1] - a[1]) / l);
            let p = at(d);
            out.push([p[0] - ty * u[1] * s, p[1] + tx * u[1] * s]);
        }
    }
    out.dedup_by(|a, b| dist(*a, *b) < 1e-9);
    out
}

/// One row of a motif fill from `a` to `b` (same y, in the fill's own frame). A motif that would
/// leave the shape is replaced by a straight stitch.
pub fn motif_row(
    a: f64,
    b: f64,
    y: f64,
    motif: Motif,
    size: f64,
    inside: impl Fn(Pt) -> bool,
) -> Vec<Pt> {
    let n = ((b - a) / size).floor() as usize;
    let mut out = Vec::new();
    if n == 0 {
        return out;
    }
    let x0 = (a + b - n as f64 * size) / 2.0;
    let shape = unit_motif(motif);
    let stamps: Vec<(Vec<Pt>, bool)> = (0..n)
        .map(|k| {
            let pts: Vec<Pt> = shape
                .iter()
                .map(|u| [x0 + (k as f64 + u[0]) * size, y + u[1] * size])
                .collect();
            // The ends sit on the row, which is inside by construction.
            let fits = pts[1..pts.len() - 1].iter().all(|&p| inside(p));
            (pts, fits)
        })
        .collect();
    // Straight stitches only bridge between motifs; none lead in or trail off.
    let first = stamps.iter().position(|s| s.1).unwrap_or(n);
    let last = stamps.iter().rposition(|s| s.1).map_or(0, |k| k + 1);
    for (pts, fits) in stamps.into_iter().take(last).skip(first) {
        if fits {
            out.extend(pts);
        } else {
            out.extend([pts[0], pts[pts.len() - 1]]);
        }
    }
    out.dedup_by(|a, b| dist(*a, *b) < 1e-9);
    out
}

/// The nearest point of a closed ring to `p`, as (segment, point, distance).
fn nearest(ring: &[Pt], p: Pt) -> (usize, Pt, f64) {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = d[0] * d[0] + d[1] * d[1];
            let t = if l2 < 1e-18 {
                0.0
            } else {
                (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
            };
            let q = lerp(a, b, t);
            (i, q, dist(p, q))
        })
        .min_by(|x, y| x.2.total_cmp(&y.2))
        .expect("rings are not empty")
}

/// The closed ring as an open path starting and ending at its point nearest `from`.
fn lap(ring: &[Pt], from: Pt) -> Vec<Pt> {
    let (i, q, _) = nearest(ring, from);
    let n = ring.len();
    let mut out = vec![q];
    out.extend((1..=n).map(|k| ring[(i + k) % n]));
    out.push(q);
    out
}

/// Spirals through nested loops. `levels` are concentric insets `gap` apart, outermost first
/// (see `knockout::insets`). Each spiral sews its outermost loop, then drifts evenly from each
/// loop to the next one in, so there is no seam where one loop steps to another.
pub fn spirals(levels: &[Vec<Vec<Pt>>], gap: f64) -> Vec<Vec<Pt>> {
    let mut used: Vec<Vec<bool>> = levels.iter().map(|l| vec![false; l.len()]).collect();
    let mut out = Vec::new();
    for first in 0..levels.len() {
        for r in 0..levels[first].len() {
            if std::mem::replace(&mut used[first][r], true) {
                continue;
            }
            let mut ring = &levels[first][r];
            let mut path = lap(ring, ring[0]);
            for (level, rings) in levels.iter().enumerate().skip(first + 1) {
                let here = path[path.len() - 1];
                let next = rings
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| !used[level][*k])
                    .map(|(k, c)| (k, nearest(c, here).2))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .filter(|(_, d)| *d < gap * 1.8);
                let Some((k, _)) = next else { break };
                used[level][k] = true;
                let inner = &rings[k];
                let around = lap(ring, here);
                let total: f64 = around.windows(2).map(|w| dist(w[0], w[1])).sum();
                let mut done = 0.0;
                for w in around.windows(2) {
                    // Short steps, so the drift is even on long straight sides too.
                    let len = dist(w[0], w[1]);
                    let n = len.ceil().max(1.0) as usize;
                    for j in 1..=n {
                        let p = lerp(w[0], w[1], j as f64 / n as f64);
                        let t = ((done + len * j as f64 / n as f64) / total.max(1e-9)).min(1.0);
                        let (_, q, d) = nearest(inner, p);
                        // Where the inner loop has pulled far away (a sharp corner), stay near.
                        let reach = (gap * 3.0 / d.max(1e-9)).min(1.0);
                        path.push(lerp(p, q, t * reach));
                    }
                    done += len;
                }
                ring = inner;
            }
            // Close the middle with one full lap of the last loop.
            let here = path[path.len() - 1];
            path.extend(lap(ring, here));
            path.dedup_by(|a, b| dist(*a, *b) < 1e-6);
            out.push(path);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: [Pt; 3] = [[0.0, 0.0], [2.0, 0.0], [4.0, 0.0]];

    #[test]
    fn bean_sews_each_stitch_three_times() {
        assert_eq!(bean(&LINE).len(), 1 + 2 * 3);
        assert_eq!(*bean(&LINE).last().unwrap(), [4.0, 0.0]);
    }

    #[test]
    fn chain_makes_loops_on_both_sides_and_returns() {
        let c = chain(&LINE);
        assert!(c.iter().any(|p| p[1] > 0.3) && c.iter().any(|p| p[1] < -0.3));
        assert_eq!(c[0], *c.last().unwrap());
    }

    #[test]
    fn motif_lines_fit_the_path() {
        for m in [
            Motif::Diamond,
            Motif::Wave,
            Motif::Zigzag,
            Motif::Leaf,
            Motif::Star,
        ] {
            let p = motif_line(&[[0.0, 0.0], [23.0, 0.0]], m, 5.0);
            assert!(dist(p[0], [0.0, 0.0]) < 1e-6);
            assert!(dist(*p.last().unwrap(), [23.0, 0.0]) < 1e-6);
            assert!(
                p.iter()
                    .all(|q| q[1].abs() <= 2.5 && (-0.01..=23.01).contains(&q[0]))
            );
        }
    }

    #[test]
    fn a_spiral_is_one_line_with_even_gaps() {
        let sq = vec![vec![
            [-10.0, -10.0],
            [10.0, -10.0],
            [10.0, 10.0],
            [-10.0, 10.0],
        ]];
        let levels = crate::knockout::insets(&sq, 1.0);
        let s = spirals(&levels, 1.0);
        assert_eq!(s.len(), 1);
        assert!(s[0].iter().flatten().all(|v| v.abs() <= 10.0));
        // The thread passes within a row's spacing of every point of the shape.
        for gx in -9..=9 {
            for gy in -9..=9 {
                let p = [gx as f64, gy as f64];
                let d = s[0]
                    .windows(2)
                    .map(|w| nearest(&[w[0], w[1]], p).2)
                    .fold(f64::INFINITY, f64::min);
                assert!(d <= 1.0, "{p:?} is {d} from the thread");
            }
        }
    }
}
