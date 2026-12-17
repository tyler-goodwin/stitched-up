//! Auto-digitizing: turn a picture into fill objects, one per patch of color.
//!
//! The picture is averaged down to a grid of cells (no finer than [`MIN_CELL_MM`], since
//! stitches can't show more). The threads are the `max_colors` that together come closest to the
//! picture, and each cell takes the one that suits both its own color and its neighbours', which
//! keeps photos from breaking into speckles. Long thin marks (drawn outlines) are lifted out and
//! become running or satin lines sewn last. Patches smaller than `min_area_mm2` are absorbed by
//! the neighbor they touch most, which also cleans up anti-aliased edges. The cell outlines of
//! each remaining patch are traced, simplified, and become a fill object (a compound shape when
//! the patch has holes).
//!
//! This suits flat artwork (logos, clip art, cartoons). Photos come out as a poster: a few areas
//! of plain color.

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
    /// Sew long thin marks as lines (running or satin stitch) instead of fills.
    pub lines: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            max_colors: 6,
            skip_background: true,
            min_area_mm2: 4.0,
            lines: true,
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

    let colors = sharpen(&cells(pic, k, w, h), w, h);
    let mut threads = choose_threads(&colors, opts.max_colors.max(1));
    let mut grid = assign(&colors, &threads, w, h);
    while opts.lines
        && let Some(t) = edge_mixture(&grid, &threads, w, h, cell_mm)
    {
        threads.retain(|&k| k != t);
        grid = assign(&colors, &threads, w, h);
    }
    let background = if opts.skip_background {
        skip_background(&mut grid, w, h)
    } else {
        None
    };
    let marks = if opts.lines {
        // First settle the blurred strips along edges, which would break up the lines.
        lift_lines(&mut grid, &colors, background, w, h, cell_mm, true);
        lift_lines(&mut grid, &colors, background, w, h, cell_mm, false)
    } else {
        Vec::new()
    };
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
                pull_mm: None,
                hidden: false,
                geometry,
                stitch: fill(),
                color: ColorSpec::Jef { jef: color },
            },
        ));
    }
    patches.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    let mut out: Vec<Object> = patches.into_iter().map(|(_, o)| o).collect();
    for (color, cells) in marks {
        out.extend(line_objects(&cells, color, w, h, cell_mm, &to_mm));
    }
    out
}

/// Marks wider than this are areas to fill, not lines.
const MAX_LINE_MM: f64 = 2.4;
/// Shorter marks are specks, not lines.
const MIN_LINE_MM: f64 = 4.0;
/// Lines from this width up are satin; thinner ones are running stitch.
const MIN_SATIN_MM: f64 = 1.0;

/// Which cells lie in a part of their own color wider than a line.
fn wide_cells(grid: &[u8], w: usize, h: usize, cell_mm: f64) -> Vec<bool> {
    let r = ((MAX_LINE_MM / 2.0 / cell_mm).round() as usize).max(1);
    let mut wide = vec![false; w * h];
    for y in r..h.saturating_sub(r) {
        for x in r..w.saturating_sub(r) {
            let c = grid[y * w + x];
            let square =
                || (y - r..=y + r).flat_map(|yy| (x - r..=x + r).map(move |xx| yy * w + xx));
            if c != NONE && square().all(|i| grid[i] == c) {
                square().for_each(|i| wide[i] = true);
            }
        }
    }
    wide
}

/// A thread that is a mixture of two others and is only used in thin strips: not a color of the
/// picture but the blur along its edges.
fn edge_mixture(grid: &[u8], threads: &[u8], w: usize, h: usize, cell_mm: f64) -> Option<u8> {
    let wide = wide_cells(grid, w, h, cell_mm);
    threads.iter().copied().find(|&t| {
        let used = grid.iter().filter(|&&c| c == t).count();
        let solid = (0..grid.len()).filter(|&i| wide[i] && grid[i] == t).count();
        let others = || threads.iter().copied().filter(move |&o| o != t);
        solid * 5 < used.max(1)
            && others().any(|a| others().any(|b| a < b && is_blend(rgb(t), rgb(a), rgb(b))))
    })
}

/// Take the long thin marks off the grid: each is returned as its thread and which cells it
/// covers, and the cells are given to whatever surrounds them.
///
/// With `blends`, the strips of mixed color along the edge between two areas are dealt with
/// instead: each cell goes to the side it is closer to, and nothing is returned.
fn lift_lines(
    grid: &mut [u8],
    colors: &[Option<[u8; 3]>],
    background: Option<u8>,
    w: usize,
    h: usize,
    cell_mm: f64,
    blends: bool,
) -> Vec<(u8, Vec<bool>)> {
    let wide = wide_cells(grid, w, h, cell_mm);
    let around = |i: usize| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
            .filter(move |&p| p != (x, y))
            .filter(move |&(x, y)| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h)
            .map(move |(x, y)| y as usize * w + x as usize)
    };
    let mut seen = vec![false; w * h];
    let mut marks = Vec::new();
    let mut lifted = vec![false; w * h];
    for start in 0..grid.len() {
        let color = grid[start];
        if seen[start] || wide[start] || color == NONE {
            continue;
        }
        // Lines may run diagonally, so corners count as touching.
        seen[start] = true;
        let mut cells = vec![start];
        let (mut k, mut edges, mut attached) = (0, 0usize, 0usize);
        let mut beside: HashMap<u8, usize> = HashMap::new();
        while k < cells.len() {
            let i = cells[k];
            k += 1;
            for j in around(i) {
                let side = j == i + 1 || i == j + 1 || j == i + w || i == j + w;
                if grid[j] == color && !wide[j] {
                    if !seen[j] {
                        seen[j] = true;
                        cells.push(j);
                    }
                } else if side && grid[j] == color {
                    attached += 1;
                } else if side {
                    edges += 1;
                    *beside.entry(grid[j]).or_default() += 1;
                }
            }
        }
        // For a strip, area = length x width and perimeter is about twice the length.
        let area = cells.len() as f64 * cell_mm * cell_mm;
        let length = edges as f64 * cell_mm / 2.0;
        let width = area / length.max(cell_mm);
        // The tip of a filled shape is thin too, but stubby.
        let slender = if attached > 0 { 8.0 } else { 4.0 };
        let line = length >= MIN_LINE_MM && length >= slender * width;
        if width > MAX_LINE_MM || !(line || blends) {
            continue;
        }
        // Along the edge between two colors there is often a strip of their mixture.
        let mut sides: Vec<(u8, usize)> = beside.into_iter().collect();
        sides.sort_by_key(|&(c, n)| (std::cmp::Reverse(n), c));
        let real = |c: u8| if c == NONE { background } else { Some(c) };
        sides.retain(|s| s.1 * 6 >= edges);
        let mixed = (0..sides.len())
            .flat_map(|j| (0..j).map(move |i| (i, j)))
            .map(|(i, j)| (sides[i].0, sides[j].0))
            .filter_map(|(a, b)| Some((a, b, real(a)?, real(b)?)))
            .find(|&(_, _, ca, cb)| is_blend(rgb(color), rgb(ca), rgb(cb)));
        if let Some((a, b, ca, cb)) = mixed {
            if blends {
                for &i in &cells {
                    if let Some(c) = colors[i] {
                        let nearer_a = color_dist(c, rgb(ca)) <= color_dist(c, rgb(cb));
                        grid[i] = if nearer_a { a } else { b };
                    }
                }
            }
            continue;
        }
        if blends {
            continue;
        }
        let mut mask = vec![false; w * h];
        for &i in &cells {
            mask[i] = true;
            lifted[i] = true;
        }
        marks.push((color, mask));
    }
    // What is under the lines: the nearest other cell, spreading in from both sides.
    let mut front: Vec<usize> = (0..grid.len()).filter(|&i| !lifted[i]).collect();
    if front.is_empty() {
        grid.fill(NONE);
    }
    while !front.is_empty() {
        let mut next = Vec::new();
        for i in front {
            for j in around(i) {
                if lifted[j] {
                    lifted[j] = false;
                    grid[j] = grid[i];
                    next.push(j);
                }
            }
        }
        front = next;
    }
    marks
}

/// Whether `c` lies about on the way from `a` to `b`.
fn is_blend(c: [u8; 3], a: [u8; 3], b: [u8; 3]) -> bool {
    let v = |p: [u8; 3], q: [u8; 3]| [0, 1, 2].map(|i| f64::from(q[i]) - f64::from(p[i]));
    let dot = |p: [f64; 3], q: [f64; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let (ab, ac) = (v(a, b), v(a, c));
    let len2 = dot(ab, ab);
    if len2 < 1.0 {
        return false;
    }
    let t = dot(ac, ab) / len2;
    let off = [0, 1, 2].map(|i| ac[i] - t * ab[i]);
    // Loose, since the mixture was snapped to a thread.
    (0.05..0.95).contains(&t) && dot(off, off).sqrt() < 60.0
}

/// The strokes of a thin mark as running or satin lines.
fn line_objects(
    mask: &[bool],
    color: u8,
    w: usize,
    h: usize,
    cell_mm: f64,
    to_mm: &impl Fn(Pt) -> Pt,
) -> Vec<Object> {
    // Fill in a corner where cells only touch diagonally, so the mark is one piece.
    let mut labels: Vec<usize> = mask.iter().map(|&m| usize::from(!m)).collect();
    for y in 1..h {
        for x in 1..w {
            let (a, b, c, d) = (
                (y - 1) * w + x - 1,
                (y - 1) * w + x,
                y * w + x - 1,
                y * w + x,
            );
            if (mask[a] && mask[d] && !mask[b] && !mask[c])
                || (mask[b] && mask[c] && !mask[a] && !mask[d])
            {
                labels[if mask[a] { b } else { a }] = 0;
            }
        }
    }
    let rings: Vec<Vec<Pt>> = trace(&labels, w, h, 0)
        .into_iter()
        .map(|r| simplify_ring(&r, 0.75))
        .filter(|r| r.len() >= 3)
        .map(|r| r.into_iter().map(to_mm).collect())
        .collect();
    crate::skeleton::satin_strokes(&rings, 0.4, 0.0)
        .into_iter()
        .filter_map(|s| {
            let length: f64 = s.center.windows(2).map(|p| dist(p[0], p[1])).sum();
            if length < 1.5 {
                return None;
            }
            // Needle points alternate sides, so the middle value of their spacing is the width.
            let mut across: Vec<f64> = s.zigzag.windows(2).map(|p| dist(p[0], p[1])).collect();
            across.sort_by(f64::total_cmp);
            let width = across.get(across.len() / 2).copied().unwrap_or(cell_mm);
            let closed = length > 6.0 && dist(s.center[0], *s.center.last()?) < 2.0 * cell_mm;
            let mut points = simplify_open(&s.center, cell_mm / 3.0);
            if closed && points.len() > 3 {
                points.pop();
            }
            let stitch = if width >= MIN_SATIN_MM {
                StitchSpec::Satin {
                    width_mm: (width * 10.0).round() / 10.0,
                    density_mm: 0.4,
                    underlay: false,
                    underlay_kind: Default::default(),
                    underlay_mm: None,
                }
            } else {
                StitchSpec::Running {
                    length_mm: 2.0,
                    centerline: false,
                    style: Default::default(),
                    motif: Default::default(),
                    motif_mm: 5.0,
                }
            };
            Some(Object {
                id: None,
                group: None,
                pull_mm: None,
                hidden: false,
                geometry: Geometry::Polyline { closed: closed && points.len() > 2, points },
                stitch,
                color: ColorSpec::Jef { jef: color },
            })
        })
        .collect()
}

fn dist(a: Pt, b: Pt) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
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
        border_color: None,
        style: Default::default(),
        angle_end_deg: None,
        stagger: Default::default(),
        density_end_mm: None,
        inset_mm: 0.0,
        motif: Default::default(),
        motif_mm: 5.0,
    }
}

/// The average color of each `k`x`k` block, ignoring transparent pixels (`None` if most are).
fn cells(pic: &Picture, k: usize, w: usize, h: usize) -> Vec<Option<[u8; 3]>> {
    let mut out = vec![None; w * h];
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
                out[cy * w + cx] = Some(sum.map(|s| (s / n) as u8));
            }
        }
    }
    out
}

fn rgb(index: u8) -> [u8; 3] {
    let c = jef::palette::color(index).map_or(0, |c| c.rgb);
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

fn color_dist(a: [u8; 3], b: [u8; 3]) -> i64 {
    let pack = |[r, g, b]: [u8; 3]| u32::from_be_bytes([0, r, g, b]);
    crate::threads::distance(pack(a), pack(b))
}

/// The cells' colors with blurred edges made crisp: a cell that is a mixture of the colors on its
/// two sides takes the nearer one, or the mixtures would be matched to threads of their own.
fn sharpen(colors: &[Option<[u8; 3]>], w: usize, h: usize) -> Vec<Option<[u8; 3]>> {
    /// Colors closer than this are shading, not an edge (about 60 gray levels).
    const EDGE: i64 = 60 * 60 * 2304;
    let get = |x: i64, y: i64| {
        let inside = x >= 0 && y >= 0 && x < w as i64 && y < h as i64;
        inside.then(|| colors[y as usize * w + x as usize]).flatten()
    };
    (0..colors.len())
        .map(|i| {
            let c = colors[i]?;
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let sides = [(1, 0), (0, 1), (1, 1), (1, -1)]
                .iter()
                .flat_map(|&(dx, dy)| (1..=2).map(move |k| (k * dx, k * dy)))
                .filter_map(|(dx, dy)| Some((get(x - dx, y - dy)?, get(x + dx, y + dy)?)))
                .filter(|&(a, b)| color_dist(a, b) > EDGE && is_blend(c, a, b))
                .max_by_key(|&(a, b)| color_dist(a, b));
            Some(match sides {
                Some((a, b)) if color_dist(c, a) <= color_dist(c, b) => a,
                Some((_, b)) => b,
                None => c,
            })
        })
        .collect()
}

/// The up to `max` threads that together come closest to the picture's colors.
fn choose_threads(colors: &[Option<[u8; 3]>], max: usize) -> Vec<u8> {
    // Group the cells into coarse color bins to keep this quick.
    let mut bins: HashMap<[u8; 3], (i64, [i64; 3])> = HashMap::new();
    for c in colors.iter().flatten() {
        let b = bins.entry(c.map(|v| v >> 3)).or_default();
        b.0 += 1;
        for (sum, v) in b.1.iter_mut().zip(c) {
            *sum += i64::from(*v);
        }
    }
    let mut bins: Vec<(i64, [u8; 3])> = bins
        .into_values()
        .map(|(n, sum)| (n, sum.map(|s| (s / n) as u8)))
        .collect();
    bins.sort_unstable();
    let all: Vec<(u8, Vec<i64>)> = jef::palette::entries()
        .map(|(i, _)| (i, bins.iter().map(|b| b.0 * color_dist(b.1, rgb(i))).collect()))
        .collect();
    // Start with the best single thread and keep adding the one that helps most.
    let mut best = vec![i64::MAX / 4; bins.len()];
    let mut kept: Vec<u8> = Vec::new();
    while kept.len() < max {
        let total: i64 = best.iter().map(|&v| v.min(1 << 50)).sum();
        let Some((cost, i)) = all
            .iter()
            .map(|(i, d)| (d.iter().zip(&best).map(|(a, b)| *a.min(b)).sum::<i64>(), *i))
            .min()
        else {
            break;
        };
        if !kept.is_empty() && cost >= total {
            break;
        }
        kept.push(i);
        let d = &all.iter().find(|a| a.0 == i).unwrap().1;
        best.iter_mut().zip(d).for_each(|(b, d)| *b = (*b).min(*d));
    }
    kept
}

/// What it costs a cell to differ from one of its eight neighbours, in [`color_dist`] terms: two
/// grays about 10 levels apart.
const ROUGHNESS: i64 = 250_000;

/// A thread for every cell: close to its color, and the same as its neighbours' unless the
/// difference is plain to see.
fn assign(colors: &[Option<[u8; 3]>], threads: &[u8], w: usize, h: usize) -> Vec<u8> {
    let cost: Vec<Vec<i64>> = colors
        .iter()
        .map(|c| {
            c.map_or_else(Vec::new, |c| {
                threads.iter().map(|&t| color_dist(c, rgb(t))).collect()
            })
        })
        .collect();
    let mut pick: Vec<Option<usize>> = cost
        .iter()
        .map(|c| (0..c.len()).min_by_key(|&t| c[t]))
        .collect();
    for _ in 0..6 {
        let mut changed = false;
        for i in 0..pick.len() {
            let Some(now) = pick[i] else { continue };
            let (x, y) = (i % w, i / w);
            let mut same = vec![0i64; threads.len()];
            for yy in y.saturating_sub(1)..(y + 2).min(h) {
                for xx in x.saturating_sub(1)..(x + 2).min(w) {
                    if (xx, yy) != (x, y)
                        && let Some(t) = pick[yy * w + xx]
                    {
                        same[t] += 1;
                    }
                }
            }
            let score = |t: usize| cost[i][t] - ROUGHNESS * same[t];
            let to = (0..threads.len())
                .min_by_key(|&t| (score(t), t != now))
                .unwrap_or(now);
            if to != now {
                pick[i] = Some(to);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    pick.iter().map(|p| p.map_or(NONE, |t| threads[t])).collect()
}

/// Clear the color that covers at least half of the border cells, and say which it was.
fn skip_background(grid: &mut [u8], w: usize, h: usize) -> Option<u8> {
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
        return Some(c);
    }
    None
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
            lines: true,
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

    /// A picture painted by `color(x, y)`, 10 pixels per mm.
    fn painted(w: usize, h: usize, color: impl Fn(f64, f64) -> [u8; 3]) -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let [r, g, b] = color((i % w) as f64 / 10.0, (i / w) as f64 / 10.0);
                [r, g, b, 255]
            })
            .collect()
    }

    #[test]
    fn a_thin_drawn_outline_becomes_a_line() {
        // A yellow disc with a 0.8 mm black outline on white.
        let rgba = painted(400, 400, |x, y| {
            let d = (x - 20.0).hypot(y - 20.0);
            match d {
                _ if d < 14.0 => [255, 255, 23],
                _ if d < 14.8 => [0, 0, 0],
                _ => [255, 255, 255],
            }
        });
        let pic = Picture {
            rgba: &rgba,
            width: 400,
            height: 400,
        };
        let objs = digitize(&pic, 0.1, [0.0, 0.0], &Options::default());
        let lines: Vec<&Object> = objs
            .iter()
            .filter(|o| !matches!(o.stitch, StitchSpec::Fill { .. }))
            .collect();
        assert_eq!(objs.len() - lines.len(), 1, "one fill, the disc: {objs:?}");
        assert!(!lines.is_empty());
        let mut length = 0.0;
        for l in &lines {
            assert_eq!(l.color, ColorSpec::Jef { jef: 1 });
            let (p, _) = l.geometry.to_points();
            assert!(p.iter().all(|p| (p[0].hypot(p[1]) - 14.4).abs() < 0.5));
            length += p.windows(2).map(|s| dist(s[0], s[1])).sum::<f64>();
        }
        assert!(length > 0.9 * std::f64::consts::TAU * 14.4, "{length}");
        let off = Options {
            lines: false,
            ..Options::default()
        };
        let objs = digitize(&pic, 0.1, [0.0, 0.0], &off);
        assert!(objs.iter().all(|o| matches!(o.stitch, StitchSpec::Fill { .. })));
    }

    #[test]
    fn a_small_line_keeps_its_own_color() {
        // A big yellow disc outlined in black, and a short blue stroke beside it; edges blurred.
        let mix = |a: [f64; 3], b: [f64; 3], t: f64| {
            let t = (t / 0.3 + 0.5).clamp(0.0, 1.0);
            [0, 1, 2].map(|i| a[i] * (1.0 - t) + b[i] * t)
        };
        let rgba = painted(500, 500, |x, y| {
            let d = (x - 22.0).hypot(y - 28.0);
            let mut c = mix([255.0, 220.0, 40.0], [0.0; 3], d - 18.0);
            c = mix(c, [255.0; 3], d - 19.4);
            let off = ((x - y - 25.0).abs() / 2f64.sqrt() - 0.6).max(38.0 - x).max(x - 47.0);
            mix([30.0, 90.0, 200.0], c, off).map(|v| v as u8)
        });
        let pic = Picture {
            rgba: &rgba,
            width: 500,
            height: 500,
        };
        let objs = digitize(&pic, 0.1, [0.0, 0.0], &Options::default());
        let blue = objs
            .iter()
            .filter_map(|o| o.color.resolve().ok())
            .map(rgb)
            .any(|[r, _, b]| b > 120 && b > r.saturating_add(60));
        assert!(blue, "{:?}", objs.iter().map(|o| &o.color).collect::<Vec<_>>());
    }

    #[test]
    fn a_blurred_edge_is_not_a_line() {
        // Red meets white through a 1.2 mm wide blur.
        let rgba = painted(400, 300, |x, _| {
            let t = ((x - 18.0) / 1.2).clamp(0.0, 1.0);
            [255, (t * 255.0) as u8, (t * 255.0) as u8]
        });
        let pic = Picture {
            rgba: &rgba,
            width: 400,
            height: 300,
        };
        let opts = Options {
            skip_background: false,
            ..Options::default()
        };
        let objs = digitize(&pic, 0.1, [0.0, 0.0], &opts);
        assert!(objs.iter().all(|o| matches!(o.stitch, StitchSpec::Fill { .. })));
    }

    #[test]
    fn a_noisy_gradient_gives_a_few_clean_areas() {
        let rgba = painted(600, 400, |x, y| {
            let noise = ((x * 10.0) as i64 * 7919 + (y * 10.0) as i64 * 104_729) % 41 - 20;
            let v = (x / 60.0 * 255.0) as i64 + noise;
            [v.clamp(0, 255) as u8, 60, (255 - v).clamp(0, 255) as u8]
        });
        let pic = Picture {
            rgba: &rgba,
            width: 600,
            height: 400,
        };
        let opts = Options {
            skip_background: false,
            ..Options::default()
        };
        let objs = digitize(&pic, 0.1, [0.0, 0.0], &opts);
        assert!((3..=8).contains(&objs.len()), "{} objects", objs.len());
    }
}
