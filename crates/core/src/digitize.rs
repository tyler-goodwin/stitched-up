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

use crate::model::{ColorSpec, CurvePath, Geometry, Node, Object, StitchSpec};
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
    /// With `skip_background`, still sew areas of the background color that other colors
    /// enclose (the white of an eye). Off, they are left out too (the inside of a letter O).
    pub keep_enclosed: bool,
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
            keep_enclosed: false,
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
        skip_background(&mut grid, w, h, opts.keep_enclosed)
    } else {
        None
    };
    let reach = (MIN_WIDTH_MM / 2.0 / cell_mm).round() as usize;
    close_background_gaps(&mut grid, w, h, reach);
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
    // Sewing order: biggest first, so details go on top. `rank[id]` is each patch's place.
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&id| (std::cmp::Reverse(sizes[id]), id));
    let mut rank = vec![0; sizes.len()];
    for (n, &id) in order.iter().enumerate() {
        rank[id] = n;
    }
    let under = (UNDERLAP_MM / cell_mm).round() as usize;
    let mut patches: Vec<(usize, Object)> = Vec::new();
    for &id in &order {
        let first = labels.iter().position(|&l| l == id).unwrap();
        let color = grid[first];
        if color == NONE {
            continue;
        }
        let own: Vec<bool> = labels.iter().map(|&l| l == id).collect();
        // Run a little under the patches sewn on top, so no fabric shows at the seam when the
        // thread pulls. Never under the background or what is already sewn.
        let mut mask = own.clone();
        let mut front: Vec<usize> = (0..mask.len()).filter(|&i| mask[i]).collect();
        for _ in 0..under {
            let mut next = Vec::new();
            for i in front {
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                for (dx, dy) in [
                    (-1, 0),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (-1, -1),
                    (1, 1),
                    (-1, 1),
                    (1, -1),
                ] {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx as usize >= w || ny as usize >= h {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !mask[j] && grid[j] != NONE && rank[labels[j]] > rank[id] {
                        mask[j] = true;
                        next.push(j);
                    }
                }
            }
            front = next;
        }
        let grown: Vec<usize> = mask.iter().map(|&m| usize::from(!m)).collect();
        let paths: Vec<CurvePath> = trace(&grown, w, h, 0)
            .into_iter()
            .filter_map(|ring| fit_ring(&edge_midpoints(&ring)))
            .map(|p| CurvePath {
                nodes: p
                    .nodes
                    .into_iter()
                    .map(|n| Node {
                        at: to_mm(n.at),
                        handle_in: n.handle_in.map(to_mm),
                        handle_out: n.handle_out.map(to_mm),
                    })
                    .collect(),
                closed: true,
            })
            .collect();
        if paths.is_empty() {
            continue;
        }
        let geometry = Geometry::Curve { paths };
        // A roundish patch has no long axis: alternate, so neighbours tend to differ.
        let turn = if patches.len().is_multiple_of(2) {
            45.0
        } else {
            135.0
        };
        let angle = row_angle(&own, w).unwrap_or(turn);
        patches.push((
            sizes[id],
            Object {
                id: None,
                group: None,
                pull_mm: None,
                hidden: false,
                geometry,
                stitch: fill(angle),
                color: ColorSpec::Jef { jef: color },
            },
        ));
    }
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
        (-1..=1)
            .flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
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
        // The tip of a filled shape is thin too, but stubby. Counting cell edges makes round
        // marks look long, so slenderness is judged against the mark's thickest point: a dot is
        // as thick as it is long, a line stays thin.
        let slender = if attached > 0 { 8.0 } else { 4.0 };
        let thickest = thickness(&cells, w, h) as f64 * cell_mm;
        let line = length >= MIN_LINE_MM && length >= slender * width.max(thickest);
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
    // What is under the lines: the nearest colored cell, spreading in from both sides. The
    // background never spreads, so a fill runs under the whole of its outline and the line, sewn
    // on top, covers the fill's edge (and nothing depends on which side is scanned first).
    let mut front: Vec<usize> = (0..grid.len())
        .filter(|&i| !lifted[i] && grid[i] != NONE)
        .collect();
    for i in 0..grid.len() {
        if lifted[i] {
            grid[i] = NONE;
        }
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

/// How many cells across the thickest part of a mark is: twice the deepest a cell lies inside
/// it, less one (1 for a line one or two cells wide).
fn thickness(cells: &[usize], w: usize, h: usize) -> usize {
    let inside: std::collections::HashSet<usize> = cells.iter().copied().collect();
    let neighbours = |i: usize| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        (-1..=1)
            .flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
            .filter(move |&p| p != (x, y))
            .map(move |(x, y)| {
                (x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h)
                    .then(|| y as usize * w + x as usize)
            })
    };
    // Peel the mark from its edge inwards, one ring of cells at a time.
    let mut depth: HashMap<usize, usize> = HashMap::new();
    let mut front: Vec<usize> = cells
        .iter()
        .copied()
        .filter(|&i| neighbours(i).any(|j| j.is_none_or(|j| !inside.contains(&j))))
        .collect();
    for &i in &front {
        depth.insert(i, 1);
    }
    let mut d = 0;
    while !front.is_empty() {
        d += 1;
        let mut next = Vec::new();
        for &i in &front {
            for j in neighbours(i).flatten() {
                if inside.contains(&j) && !depth.contains_key(&j) {
                    depth.insert(j, d + 1);
                    next.push(j);
                }
            }
        }
        front = next;
    }
    (2 * d).saturating_sub(1)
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
        .map(|r| simplify_ring(&edge_midpoints(&r), 0.75))
        .filter(|r| r.len() >= 3)
        .map(|r| r.into_iter().map(to_mm).collect())
        .collect();
    let mut strokes = crate::skeleton::satin_strokes(&rings, 0.4, 0.0);
    // Where a mark is thicker (the diagonals of a ring), thinning can leave two strands side by
    // side. Keep the longer, and drop any stroke that runs entirely beside one already kept.
    let length = |c: &[Pt]| c.windows(2).map(|p| dist(p[0], p[1])).sum::<f64>();
    strokes.sort_by(|a, b| length(&b.center).total_cmp(&length(&a.center)));
    let near = (2.0 * cell_mm).max(0.6);
    let mut kept: Vec<crate::skeleton::SatinStroke> = Vec::new();
    for s in strokes {
        let beside = kept.iter().any(|k| {
            s.center
                .iter()
                .all(|&p| distance_to_path(p, &k.center) <= near)
        });
        if !beside {
            kept.push(s);
        }
    }
    let strands: Vec<Strand> = kept
        .into_iter()
        .map(|s| {
            // Needle points alternate sides, so the middle value of their spacing is the width.
            let mut across: Vec<f64> = s.zigzag.windows(2).map(|p| dist(p[0], p[1])).collect();
            across.sort_by(f64::total_cmp);
            let width = across.get(across.len() / 2).copied().unwrap_or(cell_mm);
            Strand {
                pts: s.center,
                width,
            }
        })
        .collect();
    join_strands(strands, (3.0 * cell_mm).max(0.9))
        .into_iter()
        .filter_map(|Strand { pts, width }| {
            let length: f64 = pts.windows(2).map(|p| dist(p[0], p[1])).sum();
            if length < 1.5 {
                return None;
            }
            let closed = length > 6.0 && dist(pts[0], *pts.last()?) < 2.0 * cell_mm;
            let mut points = simplify_open(&pts, cell_mm / 2.0);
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
                geometry: Geometry::Polyline {
                    closed: closed && points.len() > 2,
                    points,
                },
                stitch,
                color: ColorSpec::Jef { jef: color },
            })
        })
        .collect()
}

/// A traced line through a mark, and how wide the mark is.
struct Strand {
    pts: Vec<Pt>,
    width: f64,
}

/// Thinning breaks a drawn line wherever another meets it. Join the pieces again: two ends that
/// meet with nothing else there always join; where three or more meet, the two that carry on
/// most nearly straight join (if they turn by less than 45 degrees), so a line crossing another
/// stays one line. Lines only join others of the same kind (satin or running).
fn join_strands(mut strands: Vec<Strand>, reach: f64) -> Vec<Strand> {
    let satin = |s: &Strand| s.width >= MIN_SATIN_MM;
    loop {
        // (strand, at its end?, point, outward direction)
        let ends: Vec<(usize, bool, Pt, Pt)> = strands
            .iter()
            .enumerate()
            .filter(|(_, s)| s.pts.len() >= 2)
            .flat_map(|(i, s)| [(i, false), (i, true)].map(|(i, last)| (i, last, s)))
            .map(|(i, last, s)| {
                let pts: Vec<Pt> = if last {
                    s.pts.iter().rev().copied().collect()
                } else {
                    s.pts.clone()
                };
                // The direction over the last millimetre or so, pointing out of the strand.
                let mut far = pts[pts.len() - 1];
                let mut run = 0.0;
                for w in pts.windows(2) {
                    run += dist(w[0], w[1]);
                    if run >= 1.0 {
                        far = w[1];
                        break;
                    }
                }
                let (dx, dy) = (pts[0][0] - far[0], pts[0][1] - far[1]);
                let len = dx.hypot(dy).max(1e-9);
                (i, last, pts[0], [dx / len, dy / len])
            })
            .collect();
        let crowd = |p: Pt| ends.iter().filter(|e| dist(e.2, p) <= reach).count();
        let mut best: Option<(f64, usize, usize)> = None;
        for (a, ea) in ends.iter().enumerate() {
            for (b, eb) in ends.iter().enumerate().skip(a + 1) {
                if ea.0 == eb.0
                    || dist(ea.2, eb.2) > reach
                    || satin(&strands[ea.0]) != satin(&strands[eb.0])
                {
                    continue;
                }
                // Pointing at each other: -1 when they carry straight on.
                let facing = ea.3[0] * eb.3[0] + ea.3[1] * eb.3[1];
                let alone = crowd(ea.2) == 2 && crowd(eb.2) == 2;
                if !alone && facing > -std::f64::consts::FRAC_1_SQRT_2 {
                    continue;
                }
                if best.is_none_or(|b| facing < b.0) {
                    best = Some((facing, a, b));
                }
            }
        }
        let Some((_, a, b)) = best else {
            return strands;
        };
        let ((i, i_last, ..), (j, j_last, ..)) = (ends[a], ends[b]);
        let mut second = std::mem::take(&mut strands[j].pts);
        let second_width = strands[j].width;
        let first = &mut strands[i];
        // `first` should end where `second` starts.
        if !i_last {
            first.pts.reverse();
        }
        if j_last {
            second.reverse();
        }
        let (l1, l2) = (
            first.pts.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>(),
            second.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>(),
        );
        first.width = (first.width * l1 + second_width * l2) / (l1 + l2).max(1e-9);
        first.pts.extend(second);
        strands.remove(j);
    }
}

/// How far `p` is from the polyline `path`.
fn distance_to_path(p: Pt, path: &[Pt]) -> f64 {
    let seg = |a: Pt, b: Pt| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        dist(p, [a[0] + t * dx, a[1] + t * dy])
    };
    match path {
        [] => f64::INFINITY,
        [a] => dist(p, *a),
        _ => path
            .windows(2)
            .map(|w| seg(w[0], w[1]))
            .fold(f64::INFINITY, f64::min),
    }
}

fn dist(a: Pt, b: Pt) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// How far a patch runs under the ones sewn on top of it.
const UNDERLAP_MM: f64 = 0.4;

/// The direction of a patch's long axis in degrees (rounded to 5, in 0..180), for fill rows to
/// follow; `None` for a roundish patch, which has none.
fn row_angle(cells: &[bool], w: usize) -> Option<f64> {
    let pts: Vec<(f64, f64)> = (0..cells.len())
        .filter(|&i| cells[i])
        .map(|i| ((i % w) as f64, (i / w) as f64))
        .collect();
    let n = pts.len() as f64;
    if n < 3.0 {
        return None;
    }
    let (mx, my) = pts
        .iter()
        .fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for &(x, y) in &pts {
        sxx += (x - mx) * (x - mx) / n;
        syy += (y - my) * (y - my) / n;
        sxy += (x - mx) * (y - my) / n;
    }
    // Eigenvalues of the spread: how long and how wide the patch is.
    let half = (sxx + syy) / 2.0;
    let root = (((sxx - syy) / 2.0).powi(2) + sxy * sxy).sqrt();
    let (long, wide) = (half + root, half - root);
    if long < 1.7 * wide.max(1e-9) {
        return None;
    }
    let deg = (0.5 * (2.0 * sxy).atan2(sxx - syy)).to_degrees();
    Some(((deg / 5.0).round() * 5.0).rem_euclid(180.0))
}

fn fill(angle_deg: f64) -> StitchSpec {
    StitchSpec::Fill {
        density_mm: 0.4,
        angle_deg,
        stitch_length_mm: 3.5,
        underlay: true,
        underlay_mm: None,
        underlay_edge: true,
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
        inside
            .then(|| colors[y as usize * w + x as usize])
            .flatten()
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
        .map(|(i, _)| {
            (
                i,
                bins.iter().map(|b| b.0 * color_dist(b.1, rgb(i))).collect(),
            )
        })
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
    pick.iter()
        .map(|p| p.map_or(NONE, |t| threads[t]))
        .collect()
}

/// Clear the color that covers at least half of the border cells, and say which it was. With
/// `keep_enclosed`, only where it connects to the border: areas of it that other colors enclose
/// stay.
fn skip_background(grid: &mut [u8], w: usize, h: usize, keep_enclosed: bool) -> Option<u8> {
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
        if !keep_enclosed {
            for v in grid.iter_mut().filter(|v| **v == c) {
                *v = NONE;
            }
            return Some(c);
        }
        let mut front: Vec<usize> = (0..grid.len())
            .filter(|&i| {
                let (x, y) = (i % w, i / w);
                (x == 0 || y == 0 || x + 1 == w || y + 1 == h) && grid[i] == c
            })
            .collect();
        for &i in &front {
            grid[i] = NONE;
        }
        while let Some(i) = front.pop() {
            let (x, y) = (i % w, i / w);
            let sides = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then_some(i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then_some(i + w),
            ];
            for j in sides.into_iter().flatten() {
                if grid[j] == c {
                    grid[j] = NONE;
                    front.push(j);
                }
            }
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
    absorb(grid, w, h, min, reach, false);
}

/// Close the gaps of skipped background inside the artwork that are too thin to stay open once
/// sewn (a hairline of white between two areas of blue), before lines are looked for: otherwise
/// the areas on either side look like thin marks with a seam.
fn close_background_gaps(grid: &mut [u8], w: usize, h: usize, reach: usize) {
    absorb(grid, w, h, 0, reach, true);
}

/// Repaint weak patches (under `min` cells, or with no square of `2 reach + 1` cells) with the
/// value they border most. With `gaps`, only enclosed background patches that are thin
/// everywhere count as weak.
fn absorb(grid: &mut [u8], w: usize, h: usize, min: usize, reach: usize, gaps: bool) {
    for _ in 0..8 {
        let (labels, sizes) = components(grid, w, h);
        let fat = thick(&labels, sizes.len(), w, h, reach);
        let mut edge = vec![false; sizes.len()];
        if gaps {
            for y in 0..h {
                for x in 0..w {
                    if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                        edge[labels[y * w + x]] = true;
                    }
                }
            }
        }
        let value: Vec<u8> = {
            let mut v = vec![NONE; sizes.len()];
            for (i, &l) in labels.iter().enumerate() {
                v[l] = grid[i];
            }
            v
        };
        let weak = |l: usize| {
            if gaps {
                value[l] == NONE && !edge[l] && !fat[l]
            } else {
                sizes[l] < min || !fat[l]
            }
        };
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
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && labels[y as usize * w + x as usize] == id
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
/// The middle of every cell edge along a traced ring. A staircase of cells then lies within half
/// a cell of the slope it stands for, so simplifying turns it into a straight edge, while a
/// square corner is cut by only half a cell.
fn edge_midpoints(ring: &[Pt]) -> Vec<Pt> {
    let mut out = Vec::new();
    for (i, &a) in ring.iter().enumerate() {
        let b = ring[(i + 1) % ring.len()];
        let steps = dist(a, b).round().max(1.0) as usize;
        for k in 0..steps {
            let t = (k as f64 + 0.5) / steps as f64;
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
        }
    }
    out
}

/// Cells either side of a point that its turn is measured over.
const TURN_SPAN: usize = 3;
/// A turn sharper than this (radians) is a corner; anything gentler is drawn as a curve.
const CORNER_TURN: f64 = 1.0;

/// A closed curve along a traced outline (in cells): smooth through its gentle bends, with
/// sharp corners kept sharp, and straight runs kept straight. `None` for a speck.
fn fit_ring(ring: &[Pt]) -> Option<CurvePath> {
    let n = ring.len();
    if n < 3 {
        return None;
    }
    // How sharply the outline turns at each point, over a few cells so the staircase of the
    // pixels doesn't count.
    let turn = |i: usize| {
        let (a, p, b) = (
            ring[(i + n - TURN_SPAN % n) % n],
            ring[i],
            ring[(i + TURN_SPAN) % n],
        );
        let (u, v) = ([p[0] - a[0], p[1] - a[1]], [b[0] - p[0], b[1] - p[1]]);
        (u[0] * v[1] - u[1] * v[0])
            .atan2(u[0] * v[0] + u[1] * v[1])
            .abs()
    };
    let turns: Vec<f64> = (0..n).map(turn).collect();
    let corner: Vec<bool> = (0..n)
        .map(|i| {
            turns[i] > CORNER_TURN
                && (1..=TURN_SPAN).all(|d| {
                    let (before, after) = (turns[(i + n - d % n) % n], turns[(i + d) % n]);
                    turns[i] >= after && turns[i] > before
                })
        })
        .collect();
    // Start at a corner if there is one, so the simplification keeps every corner.
    let start = corner.iter().position(|&c| c).unwrap_or(0);
    let order: Vec<usize> = (0..n).map(|k| (start + k) % n).collect();
    let mut keep: Vec<usize> = Vec::new();
    let cuts: Vec<usize> = (0..n).filter(|&k| corner[order[k]]).chain([n]).collect();
    let mut from = 0;
    for &to in &cuts {
        if to <= from && !(from == 0 && to == 0) {
            continue;
        }
        let piece: Vec<Pt> = (from..=to).map(|k| ring[order[k % n]]).collect();
        if piece.len() >= 2 {
            let simple = simplify_open(&piece, 0.75);
            // Map the simplified points back to their place in the ring.
            let mut k = from;
            for q in &simple[..simple.len() - 1] {
                while ring[order[k % n]] != *q {
                    k += 1;
                }
                keep.push(k % n);
            }
        }
        from = to;
    }
    keep.dedup();
    let pts: Vec<Pt> = keep.iter().map(|&k| ring[order[k]]).collect();
    if pts.len() < 3 || area(&pts).abs() <= 0.5 {
        return None;
    }
    let m = pts.len();
    let mut sharp: Vec<bool> = keep.iter().map(|&k| corner[order[k]]).collect();
    // A point just beside a corner is where the pixels rounded it off: part of the corner.
    let near = |a: Pt, b: Pt| (a[0] - b[0]).hypot(a[1] - b[1]) < 2.0 * TURN_SPAN as f64;
    let beside: Vec<bool> = (0..m)
        .map(|i| {
            let (prev, next) = ((i + m - 1) % m, (i + 1) % m);
            (sharp[prev] && near(pts[prev], pts[i])) || (sharp[next] && near(pts[next], pts[i]))
        })
        .collect();
    for (s, b) in sharp.iter_mut().zip(beside) {
        *s |= b;
    }
    // How far the outline turns at each kept point.
    let bend: Vec<f64> = (0..m)
        .map(|i| {
            let (a, p, b) = (pts[(i + m - 1) % m], pts[i], pts[(i + 1) % m]);
            let (u, v) = ([p[0] - a[0], p[1] - a[1]], [b[0] - p[0], b[1] - p[1]]);
            (u[0] * v[1] - u[1] * v[0])
                .atan2(u[0] * v[0] + u[1] * v[1])
                .abs()
        })
        .collect();
    // Segment i, from point i to the next, is straight unless the outline between them bows out
    // to one side (the pixel staircase along a straight edge goes to both sides about equally),
    // or it carries on a bend: a gentle turn at an end that isn't a corner.
    let gentle = |i: usize| !sharp[i] && bend[i] > 0.2;
    let straight: Vec<bool> = (0..m)
        .map(|i| {
            if gentle(i) || gentle((i + 1) % m) {
                return false;
            }
            let (a, b) = (pts[i], pts[(i + 1) % m]);
            let end = if i + 1 < m { keep[i + 1] } else { n };
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy).max(1e-9);
            let side: Vec<f64> = (keep[i] + 1..end)
                .map(|k| ring[order[k % n]])
                .map(|p| ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx) / len)
                .collect();
            side.is_empty() || (side.iter().sum::<f64>() / side.len() as f64).abs() < 0.15
        })
        .collect();
    let mut path = CurvePath::smooth(&pts, true);
    for i in 0..m {
        let prev = (i + m - 1) % m;
        let node = &mut path.nodes[i];
        if sharp[i] || straight[prev] {
            node.handle_in = None;
        }
        if sharp[i] || straight[i] {
            node.handle_out = None;
        }
    }
    Some(path)
}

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
        let ColorSpec::Jef { jef } = o.color else {
            panic!()
        };
        assert_eq!(jef, jef::palette::nearest([230, 20, 20]));
        let (lo, hi) = bounds(&o.geometry);
        for (got, want) in [(lo, [-15.0, -15.0]), (hi, [5.0, 5.0])] {
            assert!(
                (got[0] - want[0]).abs() < 0.6 && (got[1] - want[1]).abs() < 0.6,
                "{lo:?} {hi:?}"
            );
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
            Geometry::Curve { paths } => assert_eq!(paths.len(), 2),
            g => panic!("{g:?}"),
        }
        assert!(
            matches!(&objs[1].geometry, Geometry::Curve { paths } if paths.len() == 1 && paths[0].closed)
        );
        // The donut's area is about pi (50² - 25²) px² at 0.25 mm² each.
        let want = std::f64::consts::PI * (50.0f64.powi(2) - 25.0f64.powi(2)) * 0.25;
        let got: f64 = rings(&objs[0].geometry)
            .iter()
            .map(|r| area(r))
            .sum::<f64>()
            .abs();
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
            keep_enclosed: false,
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
            let a: f64 = rings(&o.geometry)
                .iter()
                .map(|r| area(r))
                .sum::<f64>()
                .abs();
            assert!(a >= 3.0, "a {a} mm² patch survived");
        }
        // Everything is covered: patches add up to the whole picture (40 x 20 mm).
        let total: f64 = objs
            .iter()
            .map(|o| {
                rings(&o.geometry)
                    .iter()
                    .map(|r| area(r))
                    .sum::<f64>()
                    .abs()
            })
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
            keep_enclosed: false,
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
        assert!(
            objs.iter()
                .all(|o| matches!(o.stitch, StitchSpec::Fill { .. }))
        );
    }

    fn digitize_mm(px: usize, opts: &Options, color: impl Fn(f64, f64) -> [u8; 3]) -> Vec<Object> {
        // `px` pixels square at 0.1 mm each, centered on the origin; `color` takes mm from the
        // top left corner.
        let rgba = painted(px, px, color);
        let pic = Picture {
            rgba: &rgba,
            width: px,
            height: px,
        };
        digitize(&pic, 0.1, [0.0, 0.0], opts)
    }

    fn jef_of(o: &Object) -> u8 {
        let ColorSpec::Jef { jef } = o.color else {
            panic!()
        };
        jef
    }

    #[test]
    fn enclosed_background_is_sewn_only_when_asked() {
        // A white eye inside a red ring, on white.
        let eye = |x: f64, y: f64| {
            let d = (x - 15.0).hypot(y - 15.0);
            if d < 6.0 {
                [255, 255, 255]
            } else if d < 12.0 {
                [230, 20, 20]
            } else {
                [255, 255, 255]
            }
        };
        let white = jef::palette::nearest([255, 255, 255]);
        let plain = digitize_mm(300, &Options::default(), eye);
        assert!(plain.iter().all(|o| jef_of(o) != white), "{plain:?}");
        let opts = Options {
            keep_enclosed: true,
            ..Options::default()
        };
        let kept = digitize_mm(300, &opts, eye);
        let (lo, hi) = bounds(
            &kept
                .iter()
                .find(|o| jef_of(o) == white)
                .expect("the eye")
                .geometry,
        );
        assert!(
            hi[0] - lo[0] < 13.0,
            "only the eye, not the background: {lo:?} {hi:?}"
        );
    }

    fn drawn_lines(color: impl Fn(f64, f64) -> [u8; 3]) -> Vec<Vec<Pt>> {
        digitize_mm(400, &Options::default(), color)
            .into_iter()
            .filter(|o| !matches!(o.stitch, StitchSpec::Fill { .. }))
            .map(|o| o.geometry.to_points().0)
            .collect()
    }

    #[test]
    fn crossing_lines_stay_whole() {
        // A plus sign drawn in 0.6 mm black lines: two lines, not four pieces.
        let lines = drawn_lines(|x, y| {
            let (a, b) = ((x - 20.0).abs(), (y - 20.0).abs());
            if (a < 0.3 && b < 15.0) || (b < 0.3 && a < 15.0) {
                [0, 0, 0]
            } else {
                [255, 255, 255]
            }
        });
        assert_eq!(lines.len(), 2, "{lines:?}");
        for l in &lines {
            let span = dist(l[0], *l.last().unwrap());
            assert!(span > 27.0, "each crosses the whole sign: {span}");
        }
    }

    #[test]
    fn a_line_turning_a_corner_stays_whole_and_a_t_keeps_its_stem() {
        // An L, and separately a T: the L is one line, the T's bar is one and its stem another.
        let lines = drawn_lines(|x, y| {
            let l = (x - 5.0).abs() < 0.3 && (5.0..18.0).contains(&y)
                || (y - 18.0).abs() < 0.3 && (5.0..18.0).contains(&x);
            let t = (y - 5.0).abs() < 0.3 && (22.0..36.0).contains(&x)
                || (x - 29.0).abs() < 0.3 && (5.0..18.0).contains(&y);
            if l || t { [0, 0, 0] } else { [255, 255, 255] }
        });
        assert_eq!(lines.len(), 3, "{lines:?}");
        let bar = lines
            .iter()
            .find(|l| l.iter().all(|p| (p[1] + 15.0).abs() < 0.6))
            .expect("the T's bar is one straight line");
        assert!(dist(bar[0], *bar.last().unwrap()) > 12.0);
    }

    #[test]
    fn a_dot_is_a_fill_not_a_line() {
        // A black dot 2.4 mm across inside a white eye (both sewn) on a yellow face.
        let opts = Options {
            keep_enclosed: true,
            ..Options::default()
        };
        let objs = digitize_mm(300, &opts, |x, y| {
            let d = (x - 15.0).hypot(y - 15.0);
            if d < 1.2 {
                [0, 0, 0]
            } else if d < 4.0 {
                [255, 255, 255]
            } else if d < 13.0 {
                [255, 220, 30]
            } else {
                [255, 255, 255]
            }
        });
        let black = jef::palette::nearest([0, 0, 0]);
        let dot = objs
            .iter()
            .find(|o| jef_of(o) == black)
            .expect("the dot is kept");
        assert!(matches!(dot.stitch, StitchSpec::Fill { .. }), "{dot:?}");
    }

    #[test]
    fn a_disc_comes_out_as_a_round_curve() {
        let objs = digitize_mm(300, &Options::default(), |x, y| {
            if (x - 15.0).hypot(y - 15.0) < 10.0 {
                [200, 30, 30]
            } else {
                [255, 255, 255]
            }
        });
        let Geometry::Curve { paths } = &objs[0].geometry else {
            panic!("{:?}", objs[0].geometry)
        };
        let nodes = &paths[0].nodes;
        assert!(nodes.len() < 40, "{} nodes", nodes.len());
        assert!(
            nodes
                .iter()
                .all(|n| n.handle_in.is_some() && n.handle_out.is_some()),
            "no corners on a circle: {nodes:?}"
        );
        // It runs close to the circle all the way round.
        for p in paths[0].flatten() {
            let r = p[0].hypot(p[1]);
            assert!((r - 10.0).abs() < 0.3, "{p:?} is {r} from the middle");
        }
    }

    #[test]
    fn slanted_edges_come_out_straight() {
        // A square turned 30 degrees: each side is one straight edge, not a staircase.
        let objs = digitize_mm(300, &Options::default(), |x, y| {
            let (a, b) = (x - 15.0, y - 15.0);
            let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
            if (a * c + b * s).abs() < 8.0 && (b * c - a * s).abs() < 8.0 {
                [20, 40, 200]
            } else {
                [255, 255, 255]
            }
        });
        assert_eq!(objs.len(), 1);
        let Geometry::Curve { paths } = &objs[0].geometry else {
            panic!("{:?}", objs[0].geometry)
        };
        let nodes = &paths[0].nodes;
        assert!(nodes.len() <= 8, "{} nodes: {nodes:?}", nodes.len());
        // Each side is straight: no handle bends a long segment.
        for (i, a) in nodes.iter().enumerate() {
            let b = &nodes[(i + 1) % nodes.len()];
            if (a.at[0] - b.at[0]).hypot(a.at[1] - b.at[1]) > 3.0 {
                assert!(
                    a.handle_out.is_none() && b.handle_in.is_none(),
                    "{a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn lower_patches_run_under_the_ones_on_top() {
        // A red square on a blue one: the blue's hole is smaller than the red square.
        let objs = digitize_mm(300, &Options::default(), |x, y| {
            let inside = |r: f64| (x - 15.0).abs() < r && (y - 15.0).abs() < r;
            if inside(5.0) {
                [230, 20, 20]
            } else if inside(12.0) {
                [20, 40, 200]
            } else {
                [255, 255, 255]
            }
        });
        assert_eq!(objs.len(), 2, "{objs:?}");
        let (blue, red) = (&objs[0], &objs[1]);
        assert_eq!(
            jef_of(blue),
            jef::palette::nearest([20, 40, 200]),
            "the bigger one is sewn first"
        );
        let hole = rings(&blue.geometry)
            .into_iter()
            .map(|r| (area(&r).abs(), r))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("a hole")
            .0;
        let top = area(&rings(&red.geometry)[0]).abs();
        assert!(hole < top - 2.0, "hole {hole} mm² vs red {top} mm²");
    }

    #[test]
    fn fill_rows_follow_a_long_patch() {
        let angle = |vertical: bool| {
            let objs = digitize_mm(300, &Options::default(), |x, y| {
                let (a, b) = if vertical { (y, x) } else { (x, y) };
                if (3.0..27.0).contains(&a) && (12.0..18.0).contains(&b) {
                    [20, 40, 200]
                } else {
                    [255, 255, 255]
                }
            });
            match objs[0].stitch {
                StitchSpec::Fill { angle_deg, .. } => angle_deg,
                _ => panic!(),
            }
        };
        assert_eq!(angle(false), 0.0);
        assert_eq!(angle(true), 90.0);
    }

    #[test]
    fn a_hairline_of_background_does_not_split_an_area() {
        // A blue disc crossed by a white line 0.2 mm wide: one fill, no lines.
        let objs = digitize_mm(300, &Options::default(), |x, y| {
            let d = (x - 15.0).hypot(y - 15.0);
            if d < 12.0 && !(d > 9.0 && d < 9.2) {
                [20, 40, 200]
            } else {
                [255, 255, 255]
            }
        });
        assert_eq!(objs.len(), 1, "{objs:?}");
        assert!(matches!(objs[0].stitch, StitchSpec::Fill { .. }));
    }

    #[test]
    fn a_ring_outline_is_one_closed_line_on_its_fill() {
        let objs = digitize_mm(400, &Options::default(), |x, y| {
            let d = (x - 20.0).hypot(y - 20.0);
            if d < 9.8 {
                [250, 210, 160]
            } else if d < 10.2 {
                [20, 20, 20]
            } else {
                [255, 255, 255]
            }
        });
        let lines: Vec<&Object> = objs
            .iter()
            .filter(|o| !matches!(o.stitch, StitchSpec::Fill { .. }))
            .collect();
        assert_eq!(lines.len(), 1, "no strands beside it: {lines:?}");
        assert!(matches!(
            lines[0].geometry,
            Geometry::Polyline { closed: true, .. }
        ));
        // The fill runs under the whole outline, the same on every side.
        let fill = objs
            .iter()
            .find(|o| matches!(o.stitch, StitchSpec::Fill { .. }))
            .unwrap();
        let (lo, hi) = bounds(&fill.geometry);
        for v in [lo[0], lo[1]] {
            assert!((v + 10.0).abs() < 0.45, "{lo:?} {hi:?}");
        }
        for v in [hi[0], hi[1]] {
            assert!((v - 10.0).abs() < 0.45, "{lo:?} {hi:?}");
        }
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
            let off = ((x - y - 25.0).abs() / 2f64.sqrt() - 0.6)
                .max(38.0 - x)
                .max(x - 47.0);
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
        assert!(
            blue,
            "{:?}",
            objs.iter().map(|o| &o.color).collect::<Vec<_>>()
        );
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
        assert!(
            objs.iter()
                .all(|o| matches!(o.stitch, StitchSpec::Fill { .. }))
        );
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
