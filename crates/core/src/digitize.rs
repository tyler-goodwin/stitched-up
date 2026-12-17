//! Auto-digitizing: turn a picture into fill objects, one per patch of color.
//!
//! The picture is averaged down to a grid of cells (no finer than [`MIN_CELL_MM`], since
//! stitches can't show more), each cell snapped to the nearest Janome thread, and the threads
//! cut down to the `max_colors` most used (the rest join their nearest kept thread). Patches
//! smaller than `min_area_mm2` are absorbed by the neighbor they touch most, which also cleans up
//! anti-aliased edges. The cell outlines of each remaining patch are traced, simplified, and
//! become a fill object (a compound shape when the patch has holes).
//!
//! This suits flat artwork (logos, clip art, cartoons). Photos and gradients come out as
//! blotchy bands of color; thin lines become narrow fills rather than satin or running stitch.

use crate::model::{ColorSpec, Geometry, Object, StitchSpec};
use std::collections::HashMap;

type Pt = [f64; 2];

/// Cells are never smaller than this: detail below it can't be sewn as fill anyway.
pub const MIN_CELL_MM: f64 = 0.3;
/// Nor are there more than this many across the long side (keeps tracing quick).
const MAX_CELLS: usize = 400;
/// Patches narrower than about this everywhere are merged into a neighbor.
const MIN_WIDTH_MM: f64 = 0.9;
/// Cells marked as nothing to sew (transparent, or the skipped background).
const NONE: u8 = 0;

/// A picture as 8-bit RGBA rows, top row first.
pub struct Picture<'a> {
    pub rgba: &'a [u8],
    pub width: usize,
    pub height: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The most threads to use.
    pub max_colors: usize,
    /// Leave out the color that fills most of the picture's border (usually a plain background).
    pub skip_background: bool,
    /// Patches smaller than this (mm²) are merged into a neighbor.
    pub min_area_mm2: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            max_colors: 6,
            skip_background: true,
            min_area_mm2: 4.0,
        }
    }
}

/// Fill objects for `pic`, which is shown `mm_per_px` mm per pixel with its middle at `center`.
/// Biggest patches come first so smaller details are sewn on top of them.
pub fn digitize(pic: &Picture, mm_per_px: f64, center: Pt, opts: &Options) -> Vec<Object> {
    if pic.width == 0
        || pic.height == 0
        || pic.rgba.len() < pic.width * pic.height * 4
        || !(mm_per_px > 0.0)
    {
        return Vec::new();
    }
    // Cell size in pixels.
    let long = pic.width.max(pic.height);
    let k = (MIN_CELL_MM / mm_per_px)
        .ceil()
        .max(long.div_ceil(MAX_CELLS) as f64)
        .max(1.0) as usize;
    let (w, h) = (pic.width.div_ceil(k), pic.height.div_ceil(k));
    let cell_mm = k as f64 * mm_per_px;

    let mut grid = cells(pic, k, w, h);
    reduce_colors(&mut grid, opts.max_colors.max(1));
    if opts.skip_background {
        skip_background(&mut grid, w, h);
    }
    let min_cells = (opts.min_area_mm2 / (cell_mm * cell_mm)).ceil().max(1.0) as usize;
    // A patch must hold a block about 1 mm across somewhere, or it is a sliver (often the
    // blend along the boundary of two colors) that can't be sewn as fill.
    let reach = (MIN_WIDTH_MM / 2.0 / cell_mm).round() as usize;
    absorb_specks(&mut grid, w, h, min_cells, reach);

    // Where cell-grid vertex (x, y) lands in mm.
    let (ox, oy) = (
        center[0] - pic.width as f64 * mm_per_px / 2.0,
        center[1] - pic.height as f64 * mm_per_px / 2.0,
    );
    let to_mm = |p: Pt| {
        [
            ox + (p[0] * k as f64).min(pic.width as f64) * mm_per_px,
            oy + (p[1] * k as f64).min(pic.height as f64) * mm_per_px,
        ]
    };

    let (labels, sizes) = components(&grid, w, h);
    let mut patches: Vec<(usize, Object)> = Vec::new();
    for (id, &size) in sizes.iter().enumerate() {
        let first = labels.iter().position(|&l| l == id).unwrap();
        let color = grid[first];
        if color == NONE {
            continue;
        }
        let rings: Vec<Vec<Pt>> = trace(&labels, w, h, id)
            .into_iter()
            .map(|ring| simplify_ring(&ring, 0.75))
            .filter(|r| r.len() >= 3 && area(r).abs() > 0.5)
            .map(|r| r.into_iter().map(to_mm).collect())
            .collect();
        let geometry = match rings.len() {
            0 => continue,
            1 => Geometry::Polyline {
                points: rings.into_iter().next().unwrap(),
                closed: true,
            },
            _ => Geometry::Compound { rings },
        };
        patches.push((
            size,
            Object {
                id: None,
                group: None,
                geometry,
                stitch: fill(),
                color: ColorSpec::Jef { jef: color },
            },
        ));
    }
    patches.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    patches.into_iter().map(|(_, o)| o).collect()
}

fn fill() -> StitchSpec {
    StitchSpec::Fill {
        density_mm: 0.4,
        angle_deg: 45.0,
        stitch_length_mm: 3.5,
        underlay: true,
        underlay_mm: None,
        outline: false,
        border_mm: 0.0,
        border_density_mm: None,
        border_underlay: false,
        style: Default::default(),
        angle_end_deg: None,
        stagger: Default::default(),
    }
}

/// Average each `k`x`k` block (ignoring transparent pixels) and snap it to a thread.
fn cells(pic: &Picture, k: usize, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![NONE; w * h];
    for cy in 0..h {
        for cx in 0..w {
            let (mut sum, mut n, mut total) = ([0u64; 3], 0u64, 0u64);
            for y in cy * k..((cy + 1) * k).min(pic.height) {
                for x in cx * k..((cx + 1) * k).min(pic.width) {
                    let p = &pic.rgba[(y * pic.width + x) * 4..][..4];
                    total += 1;
                    if p[3] >= 128 {
                        n += 1;
                        for c in 0..3 {
                            sum[c] += u64::from(p[c]);
                        }
                    }
                }
            }
            if n * 2 > total {
                let avg = sum.map(|s| (s / n) as u8);
                out[cy * w + cx] = jef::palette::nearest(avg);
            }
        }
    }
    out
}

fn rgb(index: u8) -> [u8; 3] {
    let c = jef::palette::color(index).map_or(0, |c| c.rgb);
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// "Redmean" distance between two colors.
fn color_dist(a: [u8; 3], b: [u8; 3]) -> i64 {
    let (dr, dg, db) = (
        i64::from(a[0]) - i64::from(b[0]),
        i64::from(a[1]) - i64::from(b[1]),
        i64::from(a[2]) - i64::from(b[2]),
    );
    let rm = (i64::from(a[0]) + i64::from(b[0])) / 2;
    (512 + rm) * dr * dr + 1024 * dg * dg + (512 + 255 - rm) * db * db
}

/// Keep the `max` most used threads; every other cell takes its nearest kept one.
fn reduce_colors(grid: &mut [u8], max: usize) {
    let mut counts: HashMap<u8, usize> = HashMap::new();
    for &c in grid.iter().filter(|&&c| c != NONE) {
        *counts.entry(c).or_default() += 1;
    }
    let mut by_use: Vec<(u8, usize)> = counts.into_iter().collect();
    by_use.sort_by_key(|&(c, n)| (std::cmp::Reverse(n), c));
    let kept: Vec<u8> = by_use.iter().take(max).map(|&(c, _)| c).collect();
    let mut map: HashMap<u8, u8> = HashMap::new();
    for &(c, _) in &by_use {
        let to = *kept
            .iter()
            .min_by_key(|&&k| color_dist(rgb(c), rgb(k)))
            .unwrap();
        map.insert(c, to);
    }
    for c in grid.iter_mut().filter(|c| **c != NONE) {
        *c = map[c];
    }
}

/// Clear the color that covers at least half of the border cells.
fn skip_background(grid: &mut [u8], w: usize, h: usize) {
    let mut counts: HashMap<u8, usize> = HashMap::new();
    let mut border = 0;
    for y in 0..h {
        for x in 0..w {
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                border += 1;
                *counts.entry(grid[y * w + x]).or_default() += 1;
            }
        }
    }
    if let Some((&c, &n)) = counts.iter().max_by_key(|&(&c, &n)| (n, c))
        && c != NONE
        && n * 2 >= border
    {
        for v in grid.iter_mut().filter(|v| **v == c) {
            *v = NONE;
        }
    }
}

/// Label 4-connected patches of equal value: the label of every cell, and each label's size.
fn components(grid: &[u8], w: usize, h: usize) -> (Vec<usize>, Vec<usize>) {
    let mut labels = vec![usize::MAX; grid.len()];
    let mut sizes = Vec::new();
    let mut stack = Vec::new();
    for start in 0..grid.len() {
        if labels[start] != usize::MAX {
            continue;
        }
        let id = sizes.len();
        let mut size = 0;
        labels[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = (i % w, i / w);
            let mut visit = |j: usize| {
                if labels[j] == usize::MAX && grid[j] == grid[i] {
                    labels[j] = id;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        sizes.push(size);
    }
    (labels, sizes)
}

/// Whether each patch holds a full (2r+1)-cell square somewhere.
fn thick(labels: &[usize], count: usize, w: usize, h: usize, r: usize) -> Vec<bool> {
    let mut out = vec![r == 0; count];
    if r == 0 {
        return out;
    }
    for y in r..h.saturating_sub(r) {
        for x in r..w.saturating_sub(r) {
            let l = labels[y * w + x];
            if out[l] {
                continue;
            }
            out[l] = (y - r..=y + r).all(|yy| (x - r..=x + r).all(|xx| labels[yy * w + xx] == l));
        }
    }
    out
}

/// Repaint every patch under `min` cells, or with no square of `2 reach + 1` cells in it, with the
/// value it borders most, until none is left (or nothing changes).
fn absorb_specks(grid: &mut [u8], w: usize, h: usize, min: usize, reach: usize) {
    for _ in 0..8 {
        let (labels, sizes) = components(grid, w, h);
        let fat = thick(&labels, sizes.len(), w, h, reach);
        let weak = |l: usize| sizes[l] < min || !fat[l];
        let mut small: Vec<usize> = (0..sizes.len()).filter(|&l| weak(l)).collect();
        if small.is_empty() || sizes.len() == 1 {
            return;
        }
        small.sort_by_key(|&l| sizes[l]);
        let mut changed = false;
        // Count, for each small patch, the values on the far side of its edges.
        let mut borders: HashMap<usize, HashMap<u8, usize>> = HashMap::new();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if !weak(labels[i]) {
                    continue;
                }
                let mut see = |j: usize| {
                    // Prefer merging into a solid neighbor over another sliver.
                    if labels[j] != labels[i] && !weak(labels[j]) {
                        *borders
                            .entry(labels[i])
                            .or_default()
                            .entry(grid[j])
                            .or_default() += 1;
                    }
                };
                if x > 0 {
                    see(i - 1);
                }
                if x + 1 < w {
                    see(i + 1);
                }
                if y > 0 {
                    see(i - w);
                }
                if y + 1 < h {
                    see(i + w);
                }
            }
        }
        let mut repaint: HashMap<usize, u8> = HashMap::new();
        for l in small {
            if let Some(b) = borders.get(&l)
                && let Some((&v, _)) = b.iter().max_by_key(|&(&v, &n)| (n, v))
            {
                repaint.insert(l, v);
            }
        }
        for (i, v) in grid.iter_mut().enumerate() {
            if let Some(&to) = repaint.get(&labels[i])
                && *v != to
            {
                *v = to;
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// The outlines of patch `id` along cell edges, in cell-grid coordinates: one ring for the
/// outside and one per hole, the patch always on the right (+y down).
fn trace(labels: &[usize], w: usize, h: usize, id: usize) -> Vec<Vec<Pt>> {
    let inside = |x: i64, y: i64| {
        x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && labels[y as usize * w + x as usize] == id
    };
    // Directed edges keyed by their start vertex; direction as (dx, dy).
    let mut out: HashMap<(i64, i64), Vec<(i64, i64)>> = HashMap::new();
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            if !inside(x, y) {
                continue;
            }
            if !inside(x, y - 1) {
                out.entry((x, y)).or_default().push((1, 0));
            }
            if !inside(x + 1, y) {
                out.entry((x + 1, y)).or_default().push((0, 1));
            }
            if !inside(x, y + 1) {
                out.entry((x + 1, y + 1)).or_default().push((-1, 0));
            }
            if !inside(x - 1, y) {
                out.entry((x, y + 1)).or_default().push((0, -1));
            }
        }
    }
    let mut rings = Vec::new();
    let mut starts: Vec<(i64, i64)> = out.keys().copied().collect();
    starts.sort_unstable();
    for s in starts {
        while let Some(first) = out.get_mut(&s).and_then(Vec::pop) {
            let mut ring = vec![[s.0 as f64, s.1 as f64]];
            let (mut at, mut dir) = ((s.0 + first.0, s.1 + first.1), first);
            while at != s {
                let Some(choices) = out.get_mut(&at).filter(|v| !v.is_empty()) else {
                    break;
                };
                // At a corner where two patches touch diagonally, turn right (towards the
                // patch) so each 4-connected piece closes on its own.
                let right = (-dir.1, dir.0);
                let pick = choices
                    .iter()
                    .position(|&d| d == right)
                    .or_else(|| choices.iter().position(|&d| d == dir))
                    .unwrap_or(0);
                let next = choices.swap_remove(pick);
                if next != dir {
                    ring.push([at.0 as f64, at.1 as f64]);
                }
                dir = next;
                at = (at.0 + dir.0, at.1 + dir.1);
            }
            if ring.len() >= 3 {
                rings.push(ring);
            }
        }
    }
    rings
}

fn area(r: &[Pt]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| {
            let (a, b) = (r[i], r[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// Douglas-Peucker on a closed ring: turns the cell staircase into slanted edges.
fn simplify_ring(ring: &[Pt], tol: f64) -> Vec<Pt> {
    if ring.len() < 4 {
        return ring.to_vec();
    }
    // Split at the point farthest from the first, and simplify both halves as open paths.
    let far = (1..ring.len())
        .max_by(|&a, &b| {
            let d = |i: usize| (ring[i][0] - ring[0][0]).hypot(ring[i][1] - ring[0][1]);
            d(a).total_cmp(&d(b))
        })
        .unwrap();
    let mut first: Vec<Pt> = ring[..=far].to_vec();
    let mut second: Vec<Pt> = ring[far..].to_vec();
    second.push(ring[0]);
    first = simplify_open(&first, tol);
    second = simplify_open(&second, tol);
    first.pop();
    second.pop();
    first.extend(second);
    first
}

fn simplify_open(pts: &[Pt], tol: f64) -> Vec<Pt> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    let dist = |p: Pt| {
        if len < 1e-12 {
            (p[0] - a[0]).hypot(p[1] - a[1])
        } else {
            ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
        }
    };
    let (i, d) = (1..pts.len() - 1)
        .map(|i| (i, dist(pts[i])))
        .max_by(|x, y| x.1.total_cmp(&y.1))
        .unwrap();
    if d <= tol {
        return vec![a, b];
    }
    let mut left = simplify_open(&pts[..=i], tol);
    let right = simplify_open(&pts[i..], tol);
    left.pop();
    left.extend(right);
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w`x`h` picture painted by `f(x, y) -> rgba`.
    fn paint(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&f(x, y));
            }
        }
        v
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [230, 20, 20, 255];
    const BLUE: [u8; 4] = [20, 40, 200, 255];

    fn run(w: usize, h: usize, rgba: &[u8], mm_per_px: f64, opts: &Options) -> Vec<Object> {
        digitize(
            &Picture {
                rgba,
                width: w,
                height: h,
            },
            mm_per_px,
            [0.0, 0.0],
            opts,
        )
    }

    fn rings(g: &Geometry) -> Vec<Vec<Pt>> {
        g.rings().into_iter().map(|(r, _)| r).collect()
    }

    fn bounds(g: &Geometry) -> (Pt, Pt) {
        let pts: Vec<Pt> = rings(g).into_iter().flatten().collect();
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        for p in pts {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        (lo, hi)
    }

    #[test]
    fn a_square_on_white_becomes_one_fill_in_the_right_place() {
        // 100 px at 0.5 mm/px = 50 mm; a red square from px 20..60 = -15..5 mm.
        let px = paint(100, 100, |x, y| {
            if (20..60).contains(&x) && (20..60).contains(&y) {
                RED
            } else {
                WHITE
            }
        });
        let objs = run(100, 100, &px, 0.5, &Options::default());
        assert_eq!(objs.len(), 1, "the white background is skipped");
        let o = &objs[0];
        assert!(matches!(o.stitch, StitchSpec::Fill { .. }));
        let ColorSpec::Jef { jef } = o.color else { panic!() };
        assert_eq!(jef, jef::palette::nearest([230, 20, 20]));
        let (lo, hi) = bounds(&o.geometry);
        for (got, want) in [(lo, [-15.0, -15.0]), (hi, [5.0, 5.0])] {
            assert!((got[0] - want[0]).abs() < 0.6 && (got[1] - want[1]).abs() < 0.6, "{lo:?} {hi:?}");
        }
        // Clean straight edges collapse to the four corners.
        assert_eq!(rings(&o.geometry)[0].len(), 4);
    }

    #[test]
    fn a_ring_keeps_its_hole_and_an_island_inside_is_its_own_object() {
        // Red donut with a blue dot in the hole, on white.
        let px = paint(120, 120, |x, y| {
            let d = ((x as f64 - 60.0).powi(2) + (y as f64 - 60.0).powi(2)).sqrt();
            if d < 12.0 {
                BLUE
            } else if (25.0..50.0).contains(&d) {
                RED
            } else {
                WHITE
            }
        });
        let objs = run(120, 120, &px, 0.5, &Options::default());
        assert_eq!(objs.len(), 2, "{objs:?}");
        // Biggest first: the donut, a compound with its hole.
        match &objs[0].geometry {
            Geometry::Compound { rings } => assert_eq!(rings.len(), 2),
            g => panic!("{g:?}"),
        }
        assert!(matches!(objs[1].geometry, Geometry::Polyline { closed: true, .. }));
        // The donut's area is about pi (50² - 25²) px² at 0.25 mm² each.
        let want = std::f64::consts::PI * (50.0f64.powi(2) - 25.0f64.powi(2)) * 0.25;
        let got: f64 = rings(&objs[0].geometry).iter().map(|r| area(r)).sum::<f64>().abs();
        assert!((got - want).abs() / want < 0.08, "{got} vs {want}");
        // With an even-odd fill the hole is really empty: its center isn't inside.
        let rings = rings(&objs[0].geometry);
        let crossings = rings.iter().filter(|r| contains(r, [0.0, 0.0])).count();
        assert_eq!(crossings % 2, 0);
    }

    fn contains(r: &[Pt], p: Pt) -> bool {
        let mut inside = false;
        let n = r.len();
        for i in 0..n {
            let (a, b) = (r[i], r[(i + 1) % n]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            {
                inside = !inside;
            }
        }
        inside
    }

    #[test]
    fn colors_are_capped_and_specks_absorbed() {
        // Four vertical bands in four clearly different colors, plus one-pixel noise.
        let bands = [RED, BLUE, [20, 160, 40, 255], [250, 220, 0, 255]];
        let px = paint(80, 40, |x, y| {
            if (x * 7 + y * 13) % 97 == 0 {
                [0, 0, 0, 255]
            } else {
                bands[x / 20]
            }
        });
        let opts = Options {
            max_colors: 2,
            skip_background: false,
            min_area_mm2: 4.0,
        };
        let objs = run(80, 40, &px, 0.5, &opts);
        let colors: std::collections::HashSet<u8> = objs
            .iter()
            .map(|o| match o.color {
                ColorSpec::Jef { jef } => jef,
                _ => panic!(),
            })
            .collect();
        assert!(colors.len() <= 2, "{colors:?}");
        // No patch is smaller than the minimum area (the black noise is gone).
        for o in &objs {
            let a: f64 = rings(&o.geometry).iter().map(|r| area(r)).sum::<f64>().abs();
            assert!(a >= 3.0, "a {a} mm² patch survived");
        }
        // Everything is covered: patches add up to the whole picture (40 x 20 mm).
        let total: f64 = objs
            .iter()
            .map(|o| rings(&o.geometry).iter().map(|r| area(r)).sum::<f64>().abs())
            .sum();
        assert!((total - 800.0).abs() < 25.0, "{total}");
    }

    #[test]
    fn transparency_is_left_unsewn_and_diagonal_touches_stay_separate() {
        // Two red squares touching only at a corner, on a transparent background.
        let px = paint(40, 40, |x, y| {
            if (x < 20) == (y < 20) && (5..35).contains(&x) && (5..35).contains(&y) {
                RED
            } else {
                [0, 0, 0, 0]
            }
        });
        let opts = Options {
            skip_background: false,
            min_area_mm2: 1.0,
            ..Options::default()
        };
        let objs = run(40, 40, &px, 0.5, &opts);
        assert_eq!(objs.len(), 2, "{objs:?}");
        for o in &objs {
            assert_eq!(rings(&o.geometry).len(), 1);
            assert_eq!(rings(&o.geometry)[0].len(), 4, "{:?}", o.geometry);
        }
    }

    #[test]
    fn big_pictures_are_capped_and_degenerate_input_gives_nothing() {
        let px = paint(1600, 800, |x, _| if x < 800 { RED } else { BLUE });
        let opts = Options {
            skip_background: false,
            ..Options::default()
        };
        let objs = run(1600, 800, &px, 0.05, &opts);
        assert_eq!(objs.len(), 2);
        let (lo, hi) = bounds(&objs[0].geometry);
        assert!((hi[0] - lo[0] - 40.0).abs() < 0.5, "{lo:?} {hi:?}");
        assert!(run(0, 0, &[], 1.0, &opts).is_empty());
        assert!(run(2, 2, &[0; 3], 1.0, &opts).is_empty());
        assert!(run(2, 2, &[255; 16], 0.0, &opts).is_empty());
    }
}
