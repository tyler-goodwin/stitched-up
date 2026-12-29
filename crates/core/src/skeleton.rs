//! Satin lettering: turn the strokes of a filled shape (glyphs) into satin columns.
//!
//! The shape is rasterized, thinned to a one-pixel centerline (Zhang-Suen), and the centerline
//! is traced into stroke paths. Along each path the local width is measured by casting a ray
//! each way across the shape, and a zigzag is laid across the path at that width. Where strokes
//! meet, their columns overlap, which is how hand-digitized lettering looks anyway.
//!
//! This is a heuristic: it works well for strokes a few millimetres wide (letters from roughly
//! 5 to 40 mm tall) and degrades for blobs wider than a satin column should be.

type Pt = [f64; 2];

/// One stroke: its centerline (for an underlay run) and the zigzag across it.
pub struct SatinStroke {
    pub center: Vec<Pt>,
    pub zigzag: Vec<Pt>,
}

/// Raster resolution is the finer of this and `size / MAX_CELLS`.
const CELL_MM: f64 = 0.15;
const MAX_CELLS: f64 = 700.0;
/// Rays stop here, so a blob doesn't produce an absurdly wide column.
const MAX_HALF_WIDTH_MM: f64 = 6.0;
/// The needle goes this far past each edge so the column covers its outline.
const OVERSHOOT_MM: f64 = 0.1;
/// Branches shorter than this that end on another stroke are treated as skeleton noise.
const MIN_SPUR_MM: f64 = 1.0;

struct Grid {
    w: usize,
    h: usize,
    cell: f64,
    x0: f64,
    y0: f64,
    on: Vec<bool>,
}

impl Grid {
    /// Rasterize closed rings with the even-odd rule.
    fn from_rings(rings: &[Vec<Pt>]) -> Option<Grid> {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in rings.iter().flatten() {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        if !(lo[0] < hi[0] && lo[1] < hi[1]) {
            return None;
        }
        let cell = CELL_MM.max((hi[0] - lo[0]).max(hi[1] - lo[1]) / MAX_CELLS);
        // One empty pixel of margin all round keeps the thinning away from the border.
        let (x0, y0) = (lo[0] - 2.0 * cell, lo[1] - 2.0 * cell);
        let w = ((hi[0] - x0) / cell).ceil() as usize + 3;
        let h = ((hi[1] - y0) / cell).ceil() as usize + 3;
        let mut on = vec![false; w * h];
        let mut xs: Vec<f64> = Vec::new();
        for j in 0..h {
            let y = y0 + (j as f64 + 0.5) * cell;
            xs.clear();
            for ring in rings {
                let n = ring.len();
                for i in 0..n {
                    let (p, q) = (ring[i], ring[(i + 1) % n]);
                    if (p[1] <= y && q[1] > y) || (q[1] <= y && p[1] > y) {
                        xs.push(p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]));
                    }
                }
            }
            xs.sort_by(f64::total_cmp);
            for pair in xs.as_chunks::<2>().0 {
                let first = ((pair[0] - x0) / cell - 0.5).ceil().max(0.0) as usize;
                let last = ((pair[1] - x0) / cell - 0.5).floor();
                if last < 0.0 {
                    continue;
                }
                for i in first..=(last as usize).min(w - 1) {
                    on[j * w + i] = true;
                }
            }
        }
        Some(Grid {
            w,
            h,
            cell,
            x0,
            y0,
            on,
        })
    }

    /// Distance from each inside pixel to the nearest outside pixel, in mm (chamfer 1 / sqrt 2).
    fn distance_map(&self) -> Vec<f64> {
        let (w, h) = (self.w as i64, self.h as i64);
        let big = 1.0e9;
        let mut d: Vec<f64> = self
            .on
            .iter()
            .map(|&on| if on { big } else { 0.0 })
            .collect();
        let at = |d: &[f64], i: i64, j: i64| {
            if i < 0 || j < 0 || i >= w || j >= h {
                0.0
            } else {
                d[(j * w + i) as usize]
            }
        };
        let diag = std::f64::consts::SQRT_2;
        for j in 0..h {
            for i in 0..w {
                let k = (j * w + i) as usize;
                if d[k] == 0.0 {
                    continue;
                }
                let m = (at(&d, i - 1, j) + 1.0)
                    .min(at(&d, i, j - 1) + 1.0)
                    .min(at(&d, i - 1, j - 1) + diag)
                    .min(at(&d, i + 1, j - 1) + diag);
                d[k] = d[k].min(m);
            }
        }
        for j in (0..h).rev() {
            for i in (0..w).rev() {
                let k = (j * w + i) as usize;
                if d[k] == 0.0 {
                    continue;
                }
                let m = (at(&d, i + 1, j) + 1.0)
                    .min(at(&d, i, j + 1) + 1.0)
                    .min(at(&d, i + 1, j + 1) + diag)
                    .min(at(&d, i - 1, j + 1) + diag);
                d[k] = d[k].min(m);
            }
        }
        d.iter().map(|v| v * self.cell).collect()
    }

    fn get(&self, i: i64, j: i64) -> bool {
        i >= 0
            && j >= 0
            && (i as usize) < self.w
            && (j as usize) < self.h
            && self.on[j as usize * self.w + i as usize]
    }

    fn center(&self, i: usize, j: usize) -> Pt {
        [
            self.x0 + (i as f64 + 0.5) * self.cell,
            self.y0 + (j as f64 + 0.5) * self.cell,
        ]
    }

    fn contains(&self, p: Pt) -> bool {
        let i = ((p[0] - self.x0) / self.cell).floor() as i64;
        let j = ((p[1] - self.y0) / self.cell).floor() as i64;
        self.get(i, j)
    }
}

const NEIGHBOURS: [(i64, i64); 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];

/// Zhang-Suen thinning: peel boundary pixels until a one-pixel-wide skeleton remains.
fn thin(grid: &Grid) -> Vec<bool> {
    let (w, h) = (grid.w, grid.h);
    let mut img = grid.on.clone();
    let at = |img: &[bool], i: i64, j: i64| {
        i >= 0 && j >= 0 && (i as usize) < w && (j as usize) < h && img[j as usize * w + i as usize]
    };
    loop {
        let mut changed = false;
        for pass in 0..2 {
            let mut remove = Vec::new();
            for j in 1..h as i64 - 1 {
                for i in 1..w as i64 - 1 {
                    if !img[j as usize * w + i as usize] {
                        continue;
                    }
                    // P2..P9, clockwise from the pixel above.
                    let p: Vec<bool> = NEIGHBOURS
                        .iter()
                        .map(|&(dx, dy)| at(&img, i + dx, j + dy))
                        .collect();
                    let count = p.iter().filter(|&&b| b).count();
                    let transitions = (0..8).filter(|&k| !p[k] && p[(k + 1) % 8]).count();
                    let (p2, p4, p6, p8) = (p[0], p[2], p[4], p[6]);
                    let ok = if pass == 0 {
                        !(p2 && p4 && p6) && !(p4 && p6 && p8)
                    } else {
                        !(p2 && p4 && p8) && !(p2 && p6 && p8)
                    };
                    if (2..=6).contains(&count) && transitions == 1 && ok {
                        remove.push(j as usize * w + i as usize);
                    }
                }
            }
            if !remove.is_empty() {
                changed = true;
                for k in remove {
                    img[k] = false;
                }
            }
        }
        if !changed {
            return img;
        }
    }
}

/// Trace the skeleton into paths of pixel coordinates. Branch ends (degree 1) are walked first,
/// then any loops that remain. Short branches that run into another path are dropped.
fn trace(skel: &[bool], w: usize, h: usize, cell: f64) -> Vec<Vec<(usize, usize)>> {
    let nbrs = |i: usize, j: usize| -> Vec<(usize, usize)> {
        NEIGHBOURS
            .iter()
            .filter_map(|&(dx, dy)| {
                let (a, b) = (i as i64 + dx, j as i64 + dy);
                (a >= 0
                    && b >= 0
                    && (a as usize) < w
                    && (b as usize) < h
                    && skel[b as usize * w + a as usize])
                    .then_some((a as usize, b as usize))
            })
            .collect()
    };
    let mut owner = vec![usize::MAX; w * h];
    let mut paths: Vec<Vec<(usize, usize)>> = Vec::new();
    let walk = |start: (usize, usize), owner: &mut Vec<usize>, id: usize| -> Vec<(usize, usize)> {
        let mut path = vec![start];
        owner[start.1 * w + start.0] = id;
        loop {
            let cur = *path.last().unwrap();
            let options: Vec<_> = nbrs(cur.0, cur.1)
                .into_iter()
                .filter(|&(a, b)| owner[b * w + a] == usize::MAX)
                .collect();
            if options.is_empty() {
                return path;
            }
            // Keep going as straight as possible; prefer edge-adjacent steps over diagonals.
            let dir = if path.len() >= 2 {
                let prev = path[path.len() - 2];
                (cur.0 as f64 - prev.0 as f64, cur.1 as f64 - prev.1 as f64)
            } else {
                (0.0, 0.0)
            };
            let score = |&(a, b): &(usize, usize)| {
                let (dx, dy) = (a as f64 - cur.0 as f64, b as f64 - cur.1 as f64);
                let straight = dx * dir.0 + dy * dir.1;
                straight - 0.01 * (dx.abs() + dy.abs() - 1.0)
            };
            let next = *options
                .iter()
                .max_by(|a, b| score(a).total_cmp(&score(b)))
                .unwrap();
            owner[next.1 * w + next.0] = id;
            path.push(next);
        }
    };
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut rest: Vec<(usize, usize)> = Vec::new();
    for j in 0..h {
        for i in 0..w {
            if skel[j * w + i] {
                if nbrs(i, j).len() <= 1 {
                    starts.push((i, j));
                } else {
                    rest.push((i, j));
                }
            }
        }
    }
    for s in starts.into_iter().chain(rest) {
        if owner[s.1 * w + s.0] != usize::MAX {
            continue;
        }
        let id = paths.len();
        paths.push(walk(s, &mut owner, id));
    }
    // Drop spurs: short paths whose far end touches a different path.
    let min_px = (MIN_SPUR_MM / cell).ceil() as usize;
    let keep: Vec<bool> = paths
        .iter()
        .enumerate()
        .map(|(id, path)| {
            if path.len() >= min_px {
                return true;
            }
            let touches_other = |(i, j): (usize, usize)| {
                nbrs(i, j).into_iter().any(|(a, b)| {
                    let o = owner[b * w + a];
                    o != usize::MAX && o != id
                })
            };
            !(touches_other(*path.last().unwrap()) || touches_other(path[0]))
        })
        .collect();
    paths
        .into_iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(p, _)| p)
        .collect()
}

fn unit(v: Pt) -> Pt {
    let l = v[0].hypot(v[1]);
    if l < 1e-12 {
        [1.0, 0.0]
    } else {
        [v[0] / l, v[1] / l]
    }
}

/// How far from `p` along unit direction `d` the shape continues, in mm (capped).
fn reach(grid: &Grid, p: Pt, d: Pt) -> f64 {
    let step = grid.cell * 0.5;
    let mut t = 0.0;
    while t < MAX_HALF_WIDTH_MM {
        let q = [p[0] + d[0] * (t + step), p[1] + d[1] * (t + step)];
        if !grid.contains(q) {
            break;
        }
        t += step;
    }
    t
}

/// Resample a polyline at roughly `step` mm spacing.
fn resample(points: &[Pt], step: f64) -> Vec<Pt> {
    let mut out = vec![points[0]];
    let mut carry = 0.0;
    for w in points.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        let mut at = step - carry;
        while at <= len {
            let t = at / len;
            out.push([
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ]);
            at += step;
        }
        carry = len - (at - step);
    }
    let last = *points.last().unwrap();
    if out.last() != Some(&last) {
        out.push(last);
    }
    out
}

/// Finds hidden ways between the strokes of a letter.
pub struct Router {
    grid: Grid,
    dist: Vec<f64>,
}

impl Router {
    pub fn new(rings: &[Vec<Pt>]) -> Option<Router> {
        let grid = Grid::from_rings(rings)?;
        let dist = grid.distance_map();
        Some(Router { grid, dist })
    }

    /// The cell of the shape nearest `p`, within about 1 mm.
    fn cell(&self, p: Pt) -> Option<(usize, usize)> {
        let g = &self.grid;
        let at = |v: f64, o: f64| ((v - o) / g.cell).floor() as i64;
        let (ci, cj) = (at(p[0], g.x0), at(p[1], g.y0));
        let r = (1.0 / g.cell).ceil() as i64;
        (-r..=r)
            .flat_map(|dj| (-r..=r).map(move |di| (di, dj)))
            .filter(|&(di, dj)| {
                let (i, j) = (ci + di, cj + dj);
                i >= 0
                    && j >= 0
                    && (i as usize) < g.w
                    && (j as usize) < g.h
                    && g.on[j as usize * g.w + i as usize]
            })
            .min_by_key(|&(di, dj)| di * di + dj * dj)
            .map(|(di, dj)| ((ci + di) as usize, (cj + dj) as usize))
    }

    /// The shortest way from `a` to `b` inside the shape that prefers the middle of strokes, if
    /// it is at most `max` mm.
    fn path(&self, a: Pt, b: Pt, max: f64) -> Option<Vec<Pt>> {
        use std::cmp::Reverse;
        let g = &self.grid;
        let (s, e) = (self.cell(a)?, self.cell(b)?);
        let id = |(i, j): (usize, usize)| j * g.w + i;
        let mut best = vec![u32::MAX; g.w * g.h];
        let mut from = vec![usize::MAX; g.w * g.h];
        let mut heap = std::collections::BinaryHeap::new();
        best[id(s)] = 0;
        heap.push(Reverse((0u32, id(s))));
        while let Some(Reverse((cost, at))) = heap.pop() {
            if at == id(e) {
                break;
            }
            if cost > best[at] {
                continue;
            }
            let (i, j) = ((at % g.w) as i64, (at / g.w) as i64);
            for (dx, dy) in NEIGHBOURS {
                // The grid has an empty margin, so neighbours of a filled cell exist.
                let to = ((j + dy) * g.w as i64 + i + dx) as usize;
                if !g.on[to] {
                    continue;
                }
                let step = if dx != 0 && dy != 0 { 14.0 } else { 10.0 };
                let edge = 1.0 + (0.5 / self.dist[to].max(0.05)).min(4.0);
                let c = cost + (step * edge) as u32;
                if c < best[to] {
                    best[to] = c;
                    from[to] = at;
                    heap.push(Reverse((c, to)));
                }
            }
        }
        if best[id(e)] == u32::MAX {
            return None;
        }
        let mut cells = vec![id(e)];
        while cells[cells.len() - 1] != id(s) {
            cells.push(from[cells[cells.len() - 1]]);
        }
        cells.reverse();
        let pts: Vec<Pt> = cells.iter().map(|&c| g.center(c % g.w, c / g.w)).collect();
        let len: f64 = pts
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        (len <= max).then(|| resample(&pts, 1.5))
    }

    /// Join consecutive runs by sewing inside the shape instead of jumping, where a way exists.
    pub fn link(&self, runs: Vec<Vec<Pt>>, max: f64) -> Vec<Vec<Pt>> {
        let mut out: Vec<Vec<Pt>> = Vec::with_capacity(runs.len());
        for run in runs {
            if let Some(prev) = out.last_mut()
                && let (Some(&a), Some(&b)) = (prev.last(), run.first())
                && let Some(path) = self.path(a, b, max)
            {
                prev.extend(path);
                prev.extend(run);
                continue;
            }
            out.push(run);
        }
        out
    }
}

/// Satin columns for the strokes of the shape bounded by `rings` (closed, even-odd). `density`
/// is the spacing between needle holes along each edge, as for an ordinary satin.
///
/// `pull` widens every column by that much on each side. Where a stroke runs into another one it
/// stops just inside its neighbour instead of crossing to the neighbour's middle.
pub fn satin_strokes(rings: &[Vec<Pt>], density: f64, pull: f64) -> Vec<SatinStroke> {
    let Some(grid) = Grid::from_rings(rings) else {
        return Vec::new();
    };
    let skel = thin(&grid);
    let dist = grid.distance_map();
    let mut strokes = Vec::new();
    let paths = trace(&skel, grid.w, grid.h, grid.cell);
    let mut owner = vec![usize::MAX; grid.w * grid.h];
    for (id, path) in paths.iter().enumerate() {
        for &(i, j) in path {
            owner[j * grid.w + i] = id;
        }
    }
    // How far to pull back a stroke's end that runs into another stroke, else `None`.
    let junction = |id: usize, (i, j): (usize, usize)| {
        let near = (j.saturating_sub(2)..(j + 3).min(grid.h)).any(|b| {
            (i.saturating_sub(2)..(i + 3).min(grid.w)).any(|a| {
                let o = owner[b * grid.w + a];
                o != usize::MAX && o != id
            })
        });
        near.then(|| dist[j * grid.w + i] * 0.6)
    };
    for (id, path) in paths.iter().enumerate() {
        let mut raw: Vec<Pt> = path.iter().map(|&(i, j)| grid.center(i, j)).collect();
        let ends = [junction(id, path[0]), junction(id, path[path.len() - 1])];
        for end in ends {
            if let Some(back) = end {
                let cut = (back / grid.cell).round() as usize;
                // Only when a real stroke (2 mm) is left.
                if raw.len() > cut + (2.0 / grid.cell) as usize {
                    raw.drain(..cut);
                }
            }
            raw.reverse();
        }
        let center = if raw.len() >= 2 {
            resample(&raw, density / 2.0)
        } else {
            raw
        };
        let joined = ends.map(|e| if e.is_some() { End::Joined } else { End::Free });
        // A sharp turn (the point of a V or W) sews as two columns that each run into the tip,
        // rather than one that fans around it.
        let cuts = corners(&center, density / 2.0);
        let m = ((1.0 / (density / 2.0)).round() as usize).max(1);
        // The mitre at a cut: the corner and the direction across the line that splits it,
        // pointing into the piece after it.
        let mitre = |cut: usize| {
            let c = center[cut];
            let u = unit([c[0] - center[cut - m][0], c[1] - center[cut - m][1]]);
            let v = unit([center[cut + m][0] - c[0], center[cut + m][1] - c[1]]);
            (c, unit([u[0] + v[0], u[1] + v[1]]))
        };
        let mut from = 0;
        for (n, &cut) in cuts.iter().chain([&(center.len() - 1)]).enumerate() {
            let piece = center[from..=cut].to_vec();
            let kinds = [
                if n == 0 {
                    joined[0]
                } else {
                    let (c, d) = mitre(from);
                    End::Corner(c, [-d[0], -d[1]])
                },
                if n == cuts.len() {
                    joined[1]
                } else {
                    let (c, d) = mitre(cut);
                    End::Corner(c, d)
                },
            ];
            if let Some(s) = stroke(&grid, &dist, piece, density, pull, kinds) {
                strokes.push(s);
            }
            from = cut;
        }
    }
    strokes
}

/// How a stroke's end meets the rest of the letter.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// The end of the letter's stroke: padded out to its edge.
    Free,
    /// Runs into another stroke: left where it is.
    Joined,
    /// A sharp turn of the stroke: carried on straight into the tip, up to the line through the
    /// corner (`.0`) across `.1`, which points away from this piece.
    Corner(Pt, Pt),
}

/// How far a column runs past the mitre line of a sharp turn, so the two meet without a gap.
const MITRE_OVERLAP_MM: f64 = 0.2;

/// Turn (radians) above which a stroke is cut in two.
const CORNER_TURN: f64 = 1.0;

/// Indexes of `center` (spaced `step` apart) where it turns sharply. Pieces shorter than 1.5 mm
/// are not cut off.
fn corners(center: &[Pt], step: f64) -> Vec<usize> {
    let m = ((1.0 / step).round() as usize).max(1);
    let min_piece = (1.5 / step).round() as usize;
    if center.len() < 2 * min_piece + 1 {
        return Vec::new();
    }
    let turn = |i: usize| {
        let (a, b, c) = (center[i - m], center[i], center[i + m]);
        let (u, v) = (
            unit([b[0] - a[0], b[1] - a[1]]),
            unit([c[0] - b[0], c[1] - b[1]]),
        );
        (u[0] * v[0] + u[1] * v[1]).clamp(-1.0, 1.0).acos()
    };
    let lo = m.max(min_piece);
    let hi = center.len().saturating_sub(m.max(min_piece) + 1);
    let mut cuts: Vec<usize> = Vec::new();
    let mut i = lo;
    while i <= hi {
        if turn(i) > CORNER_TURN {
            // The sharpest point of this bend.
            let end = (i..=hi)
                .take_while(|&j| turn(j) > CORNER_TURN)
                .last()
                .unwrap_or(i);
            let best = (i..=end)
                .max_by(|&a, &b| turn(a).total_cmp(&turn(b)))
                .unwrap();
            if cuts.last().is_none_or(|&c| best >= c + min_piece) {
                cuts.push(best);
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    cuts
}

/// `ends` says how each end (first, last) meets the rest of the letter.
fn stroke(
    grid: &Grid,
    dist: &[f64],
    mut center: Vec<Pt>,
    density: f64,
    pull: f64,
    ends: [End; 2],
) -> Option<SatinStroke> {
    let joined = ends.map(|e| !matches!(e, End::Free));
    let over = OVERSHOOT_MM + pull;
    let step = density / 2.0;
    // A blob with no length (a dot): one short column across it, top to bottom.
    if center.len() < 2 {
        let p = *center.first()?;
        let (up, down) = (reach(grid, p, [0.0, -1.0]), reach(grid, p, [0.0, 1.0]));
        return Some(SatinStroke {
            center: vec![p],
            zigzag: vec![[p[0], p[1] - up - over], [p[0], p[1] + down + over]],
        });
    }
    // Smoothed tangent: the chord over a window around each sample.
    let k = ((0.8 / step).round() as usize).max(1);
    let tangent = |i: usize| {
        let (a, b) = (i.saturating_sub(k), (i + k).min(center.len() - 1));
        unit([center[b][0] - center[a][0], center[b][1] - center[a][1]])
    };
    // The skeleton stops about half a stroke short of each end; pad it back out.
    let widths: Vec<f64> = (0..center.len())
        .map(|i| {
            let t = tangent(i);
            let n = [-t[1], t[0]];
            reach(grid, center[i], n) + reach(grid, center[i], [-n[0], -n[1]])
        })
        .collect();
    let mut sorted = widths.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2].max(grid.cell);
    let pad = median / 2.0;
    // Near an end that runs into another stroke or a sharp turn the skeleton bends, which would
    // fan the stitches out: there, keep the direction the stroke has a width further in.
    let held = ((median / step).round() as usize).min(center.len() / 3);
    let (t0, t1) = (
        tangent(if joined[0] { held } else { 0 }),
        tangent(center.len() - 1 - if joined[1] { held } else { 0 }),
    );
    let (first, last) = (center[0], *center.last().unwrap());
    let extend = |from: Pt, t: Pt, sign: f64, pad: f64| {
        // March outward while the stroke goes on at something like its usual width, so the pad
        // stops at the stroke's end instead of running out of a curve or a pointed tip.
        let n = [-t[1], t[0]];
        let mut end = None;
        let mut e = grid.cell;
        while e <= pad {
            let q = [from[0] + sign * t[0] * e, from[1] + sign * t[1] * e];
            if !grid.contains(q)
                || reach(grid, q, n) + reach(grid, q, [-n[0], -n[1]]) < 0.5 * median
            {
                break;
            }
            end = Some(q);
            e += grid.cell;
        }
        end
    };
    // A loop has no ends to pad.
    let looped = (first[0] - last[0]).hypot(first[1] - last[1]) < 3.0 * grid.cell;
    let mut padded = Vec::with_capacity(center.len() + 2);
    // Into a sharp tip: as far as the shape goes, up to twice the stroke's width.
    let reach_for = |e: End| match e {
        End::Corner(..) => 2.0 * median,
        _ => pad,
    };
    if ends[0] != End::Joined
        && !looped
        && let Some(q) = extend(first, t0, -1.0, reach_for(ends[0]))
    {
        padded.extend(resample(&[q, first], step));
        padded.pop();
    }
    let head = padded.len();
    padded.extend(center.iter().copied());
    let before_tail = padded.len();
    if ends[1] != End::Joined
        && !looped
        && let Some(q) = extend(last, t1, 1.0, reach_for(ends[1]))
    {
        padded.extend(resample(&[last, q], step).into_iter().skip(1));
    }
    let tail = padded.len() - before_tail;
    center = padded;

    // Local half-width limit: the largest inscribed radius within a short window along the path
    // (so a stroke's padded end, close to its butt edge, isn't pinched), a little generous.
    let radius = |p: Pt| {
        let i = ((p[0] - grid.x0) / grid.cell).floor().max(0.0) as usize;
        let j = ((p[1] - grid.y0) / grid.cell).floor().max(0.0) as usize;
        dist.get(j * grid.w + i).copied().unwrap_or(0.0)
    };
    let radii: Vec<f64> = center.iter().map(|&p| radius(p)).collect();
    let win = ((1.5 / step).round() as usize).max(1);
    let caps: Vec<f64> = (0..center.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(win), (i + win).min(center.len() - 1));
            radii[a..=b].iter().cloned().fold(0.0, f64::max) * 1.3 + grid.cell
        })
        .collect();
    let mut zig = Vec::with_capacity(center.len());
    let n_pts = center.len();
    // The padding moved the ends: hold the direction over the same stretch of the old ones.
    let (lo, hi) = (
        if joined[0] { held + head } else { 0 },
        if joined[1] {
            n_pts - 1 - (held + tail).min(n_pts - 1)
        } else {
            n_pts - 1
        },
    );
    for (i, &p) in center.iter().enumerate() {
        let t = {
            let i = i.clamp(lo, hi.max(lo));
            let (a, b) = (i.saturating_sub(k), (i + k).min(n_pts - 1));
            unit([center[b][0] - center[a][0], center[b][1] - center[a][1]])
        };
        let n = [-t[1], t[0]];
        let right = (reach(grid, p, n).min(caps[i]) + over).max(0.05);
        let left = (reach(grid, p, [-n[0], -n[1]]).min(caps[i]) + over).max(0.05);
        let (s, e) = if i % 2 == 0 {
            (n, right)
        } else {
            ([-n[0], -n[1]], left)
        };
        zig.push([p[0] + s[0] * e, p[1] + s[1] * e]);
    }
    // At a sharp turn, stop each stitch at the mitre line; leave out those past it.
    let mut keep = vec![true; zig.len()];
    for end in ends {
        let End::Corner(c, d) = end else { continue };
        let side = |q: Pt| (q[0] - c[0]) * d[0] + (q[1] - c[1]) * d[1] - MITRE_OVERLAP_MM;
        for (i, z) in zig.iter_mut().enumerate() {
            let p = center[i];
            let (sp, sz) = (side(p), side(*z));
            if sp >= 0.0 {
                keep[i] = false;
            } else if sz > 0.0 {
                let t = sp / (sp - sz);
                *z = [p[0] + (z[0] - p[0]) * t, p[1] + (z[1] - p[1]) * t];
            }
        }
    }
    let center: Vec<Pt> = center
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(p, _)| *p)
        .collect();
    let zig: Vec<Pt> = zig
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(z, _)| *z)
        .collect();
    if zig.is_empty() {
        return None;
    }
    Some(SatinStroke {
        center,
        zigzag: zig,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Vec<Pt> {
        vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
    }

    fn inside_shape(rings: &[Vec<Pt>], p: Pt) -> bool {
        let mut inside = false;
        for r in rings {
            for i in 0..r.len() {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                if (a[1] > p[1]) != (b[1] > p[1])
                    && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// Every needle point must lie in the shape (or within `slack` mm of it).
    fn assert_within(rings: &[Vec<Pt>], strokes: &[SatinStroke], slack: f64) {
        for s in strokes {
            for &p in s.zigzag.iter().chain(&s.center) {
                let near = |dx: f64, dy: f64| inside_shape(rings, [p[0] + dx, p[1] + dy]);
                let d = slack * std::f64::consts::FRAC_1_SQRT_2;
                let corner = [(d, d), (d, -d), (-d, d), (-d, -d)];
                assert!(
                    inside_shape(rings, p)
                        || near(slack, 0.0)
                        || near(-slack, 0.0)
                        || near(0.0, slack)
                        || near(0.0, -slack)
                        || corner.iter().any(|&(x, y)| near(x, y)),
                    "stitch at {p:?} is outside the shape"
                );
            }
        }
    }

    #[test]
    fn a_straight_bar_becomes_one_column_as_wide_as_the_bar() {
        // 3 mm wide, 20 mm long.
        let rings = vec![rect(0.0, 0.0, 20.0, 3.0)];
        let strokes = satin_strokes(&rings, 0.4, 0.0);
        assert_eq!(strokes.len(), 1, "one stroke");
        let z = &strokes[0].zigzag;
        assert!(z.len() > 80, "dense zigzag along 20 mm: {}", z.len());
        // Stitches alternate between the two long edges (y near 0 and y near 3).
        let ys: Vec<f64> = z.iter().map(|p| p[1]).collect();
        for pair in ys.windows(2) {
            assert!(
                (pair[0] - pair[1]).abs() > 2.4,
                "{pair:?}: should span the bar"
            );
        }
        // The column reaches both ends of the bar, not just the skeleton.
        let (min_x, max_x) = z
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
        assert!(min_x < 0.6 && max_x > 19.4, "x range {min_x}..{max_x}");
        assert_within(&rings, &strokes, 0.3);
    }

    #[test]
    fn a_vertical_bar_is_stitched_across_its_width() {
        let rings = vec![rect(5.0, 0.0, 2.5, 18.0)];
        let strokes = satin_strokes(&rings, 0.4, 0.0);
        assert_eq!(strokes.len(), 1);
        let xs: Vec<f64> = strokes[0].zigzag.iter().map(|p| p[0]).collect();
        assert!(
            xs.windows(2).all(|w| (w[0] - w[1]).abs() > 1.9),
            "stitches cross the 2.5 mm bar"
        );
        assert_within(&rings, &strokes, 0.3);
    }

    #[test]
    fn an_l_shape_is_covered_by_columns_that_stay_inside() {
        // An L: 3 mm strokes, 20 mm tall and 14 mm wide.
        let l = vec![
            [0.0, 0.0],
            [3.0, 0.0],
            [3.0, 17.0],
            [14.0, 17.0],
            [14.0, 20.0],
            [0.0, 20.0],
        ];
        let rings = vec![l];
        let strokes = satin_strokes(&rings, 0.4, 0.0);
        assert!(!strokes.is_empty());
        assert_within(&rings, &strokes, 0.3);
        let all: Vec<Pt> = strokes
            .iter()
            .flat_map(|s| s.zigzag.iter().copied())
            .collect();
        // Both arms are reached: a point near the top of the stem and one near the foot's end.
        assert!(
            all.iter().any(|p| p[1] < 2.0 && p[0] < 4.0),
            "top of the stem"
        );
        assert!(
            all.iter().any(|p| p[0] > 12.0 && p[1] > 16.0),
            "end of the foot"
        );
    }

    #[test]
    fn a_ring_traces_as_a_closed_loop_and_leaves_the_hole_alone() {
        // An annulus: 16 mm outer, 10 mm hole, so a 3 mm stroke.
        let rings = vec![rect(0.0, 0.0, 16.0, 16.0), rect(3.0, 3.0, 10.0, 10.0)];
        let strokes = satin_strokes(&rings, 0.4, 0.0);
        assert!(!strokes.is_empty());
        assert_within(&rings, &strokes, 0.3);
        for s in &strokes {
            for &p in &s.zigzag {
                let in_hole = p[0] > 3.4 && p[0] < 12.6 && p[1] > 3.4 && p[1] < 12.6;
                assert!(!in_hole, "stitch in the hole at {p:?}");
            }
        }
    }

    #[test]
    fn a_sharp_turn_is_found_once_at_its_point() {
        // A V's center line, 0.2 mm steps: down 10 mm, then up again.
        let mut line: Vec<Pt> = (0..=50).map(|i| [i as f64 * 0.1, i as f64 * 0.2]).collect();
        line.extend((1..=50).map(|i| [5.0 + i as f64 * 0.1, 10.0 - i as f64 * 0.2]));
        assert_eq!(corners(&line, 0.2236), vec![50]);
        // A gentle curve has none.
        let arc: Vec<Pt> = (0..100)
            .map(|i| {
                let a = i as f64 * 0.01;
                [20.0 * a.cos(), 20.0 * a.sin()]
            })
            .collect();
        assert!(corners(&arc, 0.2).is_empty());
    }

    #[test]
    fn the_points_of_a_w_are_mitred_not_fanned() {
        let p = crate::Project::from_json(
            r##"{"objects":[{"geometry":{"type":"text","text":"W","x":0,"y":0,"height_mm":15},
            "stitch":{"type":"satin"},"color":"#000000"}]}"##,
        )
        .unwrap();
        let w: Vec<Vec<Pt>> = p.objects[0]
            .geometry
            .rings()
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        let strokes = satin_strokes(&w, 0.4, 0.0);
        let all: Vec<Pt> = strokes.iter().flat_map(|s| s.zigzag.clone()).collect();
        assert_eq!(crate::crowd::crowded_spots(&all, 0.3, 5), 0);
        assert!(
            strokes.len() >= 4,
            "each arm is its own column: {}",
            strokes.len()
        );
        assert_within(&w, &strokes, 0.4);
    }

    #[test]
    fn a_dot_gets_a_short_column() {
        let rings = vec![rect(0.0, 0.0, 1.6, 1.6)];
        let strokes = satin_strokes(&rings, 0.4, 0.0);
        assert!(!strokes.is_empty(), "small shapes still get stitched");
        assert_within(&rings, &strokes, 0.3);
    }

    #[test]
    fn empty_input_gives_nothing() {
        assert!(satin_strokes(&[], 0.4, 0.0).is_empty());
        assert!(satin_strokes(&[vec![[0.0, 0.0], [1.0, 0.0]]], 0.4, 0.0).is_empty());
    }
}
