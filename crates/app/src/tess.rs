//! Turn closed outlines into triangles for drawing a filled shape, even-odd, so concave shapes
//! and holes come out right. egui only fills convex polygons by itself.

type Pt = [f64; 2];

/// Triangles covering the area enclosed by `rings` under the even-odd rule.
///
/// The plane is cut into horizontal bands at every vertex height. Inside a band no edge starts
/// or ends, so the edges crossing it are straight and (for a simple outline) do not cross; pairing
/// them left to right gives trapezoids that are exactly inside. Self-crossing outlines are only
/// approximated.
///
/// Parts that lie apart (the letters of a word) are done one at a time, or the vertices of each
/// would cut all the others into needless slivers.
pub fn triangulate(rings: &[Vec<Pt>]) -> Vec<[Pt; 3]> {
    let mut parts: Vec<(Pt, Pt, Vec<&Vec<Pt>>)> = Vec::new();
    for ring in rings.iter().filter(|r| r.len() >= 3) {
        let (mut lo, mut hi) = (ring[0], ring[0]);
        for p in ring {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let mut members = vec![ring];
        // Absorb every part this one's box touches; growing may reach further parts.
        while let Some(k) = parts
            .iter()
            .position(|(l, h, _)| l[0] <= hi[0] && h[0] >= lo[0] && l[1] <= hi[1] && h[1] >= lo[1])
        {
            let (l, h, more) = parts.swap_remove(k);
            lo = [lo[0].min(l[0]), lo[1].min(l[1])];
            hi = [hi[0].max(h[0]), hi[1].max(h[1])];
            members.extend(more);
        }
        parts.push((lo, hi, members));
    }
    parts.iter().flat_map(|(_, _, r)| cut_up(r)).collect()
}

fn cut_up(rings: &[&Vec<Pt>]) -> Vec<[Pt; 3]> {
    struct Edge {
        top: Pt,
        bottom: Pt,
    }
    let mut edges: Vec<Edge> = Vec::new();
    let mut ys: Vec<f64> = Vec::new();
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        for k in 0..n {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            ys.push(a[1]);
            if (a[1] - b[1]).abs() < 1e-12 {
                continue; // horizontal edges bound no band
            }
            let (top, bottom) = if a[1] < b[1] { (a, b) } else { (b, a) };
            edges.push(Edge { top, bottom });
        }
    }
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    edges.sort_by(|a, b| a.top[1].total_cmp(&b.top[1]));

    let x_at = |e: &Edge, y: f64| {
        let t = (y - e.top[1]) / (e.bottom[1] - e.top[1]);
        e.top[0] + (e.bottom[0] - e.top[0]) * t
    };
    let mut out = Vec::new();
    let mut active: Vec<&Edge> = Vec::new();
    let mut next = 0; // first edge not yet started
    for w in ys.windows(2) {
        let (y0, y1) = (w[0], w[1]);
        let mid = (y0 + y1) / 2.0;
        while next < edges.len() && edges[next].top[1] <= y0 + 1e-9 {
            active.push(&edges[next]);
            next += 1;
        }
        active.retain(|e| e.bottom[1] >= y1 - 1e-9);
        let mut crossing: Vec<&Edge> = active.clone();
        crossing.sort_by(|a, b| x_at(a, mid).total_cmp(&x_at(b, mid)));
        for pair in crossing.as_chunks::<2>().0 {
            let (l, r) = (pair[0], pair[1]);
            let quad = [
                [x_at(l, y0), y0],
                [x_at(r, y0), y0],
                [x_at(r, y1), y1],
                [x_at(l, y1), y1],
            ];
            out.push([quad[0], quad[1], quad[2]]);
            out.push([quad[0], quad[2], quad[3]]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(tris: &[[Pt; 3]]) -> f64 {
        tris.iter()
            .map(|t| {
                ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
                    - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]))
                    .abs()
                    / 2.0
            })
            .sum()
    }

    fn square(x: f64, y: f64, s: f64) -> Vec<Pt> {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    fn shoelace(p: &[Pt]) -> f64 {
        let n = p.len();
        (0..n)
            .map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1])
            .sum::<f64>()
            .abs()
            / 2.0
    }

    #[test]
    fn a_square_is_its_area() {
        assert!((area(&triangulate(&[square(0.0, 0.0, 10.0)])) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_hole_is_left_open() {
        let t = triangulate(&[square(0.0, 0.0, 30.0), square(10.0, 10.0, 10.0)]);
        assert!((area(&t) - 800.0).abs() < 1e-9, "{}", area(&t));
        // No triangle's center falls inside the hole.
        for tri in &t {
            let c = [
                (tri[0][0] + tri[1][0] + tri[2][0]) / 3.0,
                (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0,
            ];
            assert!(
                !(c[0] > 10.0 && c[0] < 20.0 && c[1] > 10.0 && c[1] < 20.0),
                "{c:?}"
            );
        }
    }

    #[test]
    fn a_concave_star_matches_its_polygon_area() {
        let star: Vec<Pt> = (0..10)
            .map(|k| {
                let r = if k % 2 == 0 { 20.0 } else { 8.0 };
                let a = std::f64::consts::TAU * k as f64 / 10.0 - std::f64::consts::FRAC_PI_2;
                [r * a.cos(), r * a.sin()]
            })
            .collect();
        let t = triangulate(std::slice::from_ref(&star));
        assert!(
            (area(&t) - shoelace(&star)).abs() < 1e-6,
            "{} vs {}",
            area(&t),
            shoelace(&star)
        );
    }

    #[test]
    fn an_l_shape_and_separate_pieces() {
        let l = vec![
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 5.0],
            [5.0, 5.0],
            [5.0, 20.0],
            [0.0, 20.0],
        ];
        assert!((area(&triangulate(std::slice::from_ref(&l))) - 175.0).abs() < 1e-9);
        let two = triangulate(&[square(0.0, 0.0, 4.0), square(10.0, 1.0, 4.0)]);
        assert!((area(&two) - 32.0).abs() < 1e-9, "two disjoint squares");
    }

    #[test]
    fn degenerate_input_gives_nothing() {
        assert!(triangulate(&[]).is_empty());
        assert!(triangulate(&[vec![[0.0, 0.0], [1.0, 1.0]]]).is_empty());
        // All points on one horizontal line: no area.
        assert!(triangulate(&[vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]]]).is_empty());
    }
}
