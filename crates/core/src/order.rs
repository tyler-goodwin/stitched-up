//! Group objects of the same thread color so the machine changes thread less often.
//!
//! Objects normally sew in file order, and a later object covers an earlier one where they
//! overlap, so the order matters wherever areas can touch. This only ever moves an object ahead
//! of another when their bounding boxes (grown by a margin) are disjoint, which makes the result
//! look identical: every pair that could overlap keeps its original order.

type Pt = [f64; 2];

/// What the scheduler needs to know about an object.
#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub color: u8,
    /// The area the object can cover, or `None` if unknown (then it keeps its place relative to
    /// everything).
    pub bbox: Option<(Pt, Pt)>,
}

fn touches(a: &Item, b: &Item, margin: f64) -> bool {
    match (a.bbox, b.bbox) {
        (Some((al, ah)), Some((bl, bh))) => {
            al[0] - margin <= bh[0]
                && ah[0] + margin >= bl[0]
                && al[1] - margin <= bh[1]
                && ah[1] + margin >= bl[1]
        }
        _ => true,
    }
}

fn center(it: &Item) -> Pt {
    it.bbox.map_or([0.0, 0.0], |(l, h)| {
        [(l[0] + h[0]) / 2.0, (l[1] + h[1]) / 2.0]
    })
}

/// Hands out objects to sew one at a time, so the choice of the next can use where the needle
/// really ended up. Two objects whose areas (plus a margin) could overlap are never reordered.
pub struct Scheduler {
    items: Vec<Item>,
    /// Points on each object's outline, to measure real travel to it; empty uses box centers.
    outlines: Vec<Vec<Pt>>,
    blocked_by: Vec<usize>,
    unlocks: Vec<Vec<usize>>,
    ready: Vec<usize>,
    color: Option<u8>,
    at: Pt,
}

impl Scheduler {
    /// `regroup` lets objects of one thread move together past other threads; without it the
    /// thread sequence stays as listed and only neighbours of the same color are reordered.
    pub fn new(items: Vec<Item>, outlines: Vec<Vec<Pt>>, margin: f64, regroup: bool) -> Self {
        let n = items.len();
        // blocked_by[j]: how many earlier objects must be sewn before j; unlocks[i]: who i unblocks.
        let mut blocked_by = vec![0usize; n];
        let mut unlocks: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut block = vec![0usize; n];
        for j in 1..n {
            block[j] = block[j - 1] + usize::from(items[j].color != items[j - 1].color);
        }
        for j in 0..n {
            for i in 0..j {
                if (!regroup && block[i] != block[j]) || touches(&items[i], &items[j], margin) {
                    blocked_by[j] += 1;
                    unlocks[i].push(j);
                }
            }
        }
        let ready = (0..n).filter(|&j| blocked_by[j] == 0).collect();
        Scheduler {
            items,
            outlines,
            blocked_by,
            unlocks,
            ready,
            color: None,
            at: [0.0, 0.0],
        }
    }

    fn cost(&self, j: usize, needle: Pt) -> f64 {
        match self.outlines.get(j) {
            Some(pts) => pts
                .iter()
                .map(|&p| dist2(p, needle))
                .min_by(f64::total_cmp)
                .unwrap_or(f64::INFINITY),
            None => dist2(center(&self.items[j]), self.at),
        }
    }

    /// The next object to sew, with the needle at `needle`.
    pub fn next(&mut self, needle: Option<Pt>) -> Option<usize> {
        let needle = needle.unwrap_or([0.0, 0.0]);
        let items = &self.items;
        let ready = &self.ready;
        // Stay on the current thread if anything ready uses it; otherwise switch to the thread
        // with the most ready objects (the earliest-listed one on a tie).
        let pick_color = match self
            .color
            .filter(|c| ready.iter().any(|&j| items[j].color == *c))
        {
            Some(c) => c,
            None => {
                let score = |c: u8| {
                    let same = ready.iter().filter(|&&k| items[k].color == c);
                    (
                        same.clone().count(),
                        std::cmp::Reverse(same.min().copied().unwrap_or(usize::MAX)),
                    )
                };
                ready
                    .iter()
                    .map(|&j| items[j].color)
                    .max_by_key(|&c| score(c))?
            }
        };
        // Among those, the one nearest to where the needle is now (the earliest on a tie).
        let pos = ready
            .iter()
            .enumerate()
            .filter(|(_, j)| items[**j].color == pick_color)
            .map(|(p, &j)| (p, j, self.cost(j, needle)))
            .min_by(|a, b| a.2.total_cmp(&b.2).then(a.1.cmp(&b.1)))?
            .0;
        let j = self.ready.swap_remove(pos);
        self.color = Some(pick_color);
        self.at = center(&self.items[j]);
        for k in std::mem::take(&mut self.unlocks[j]) {
            self.blocked_by[k] -= 1;
            if self.blocked_by[k] == 0 {
                self.ready.push(k);
            }
        }
        Some(j)
    }
}

/// A sewing order (a permutation of `0..items.len()`) with as few color changes as a greedy
/// pass can manage, never reordering two objects whose areas (plus `margin` mm) could overlap.
#[cfg(test)]
pub fn group_colors(items: &[Item], margin: f64) -> Vec<usize> {
    let mut s = Scheduler::new(items.to_vec(), Vec::new(), margin, true);
    std::iter::from_fn(|| s.next(None)).collect()
}

fn dist2(a: Pt, b: Pt) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

/// How many times the thread changes when sewing `items` in `order`.
#[cfg(test)]
fn color_changes(items: &[Item], order: &[usize]) -> usize {
    order
        .windows(2)
        .filter(|w| items[w[0]].color != items[w[1]].color)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(color: u8, x: f64, y: f64, s: f64) -> Item {
        Item {
            color,
            bbox: Some(([x, y], [x + s, y + s])),
        }
    }

    fn is_permutation(order: &[usize], n: usize) -> bool {
        let mut seen = vec![false; n];
        order.len() == n
            && order
                .iter()
                .all(|&i| i < n && !std::mem::replace(&mut seen[i], true))
    }

    #[test]
    fn separate_objects_of_alternating_colors_are_grouped() {
        // red blue red blue red, all far apart.
        let items: Vec<Item> = (0..5)
            .map(|k| item(if k % 2 == 0 { 1 } else { 2 }, k as f64 * 50.0, 0.0, 10.0))
            .collect();
        let before: Vec<usize> = (0..5).collect();
        assert_eq!(color_changes(&items, &before), 4);
        let order = group_colors(&items, 1.0);
        assert!(is_permutation(&order, 5));
        assert_eq!(color_changes(&items, &order), 1, "{order:?}");
    }

    #[test]
    fn overlapping_objects_keep_their_order() {
        // 0 red, 1 blue on top of it, 2 red on top of both: nothing may move.
        let items = [
            item(1, 0.0, 0.0, 20.0),
            item(2, 5.0, 5.0, 20.0),
            item(1, 10.0, 10.0, 20.0),
        ];
        assert_eq!(group_colors(&items, 0.5), vec![0, 1, 2]);
    }

    #[test]
    fn every_overlapping_pair_keeps_its_relative_order() {
        // A messy mix: check the invariant, not a particular answer.
        let mut items = Vec::new();
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f64 / (1u32 << 24) as f64
        };
        for _ in 0..40 {
            let color = (next() * 4.0) as u8 + 1;
            items.push(item(
                color,
                next() * 80.0,
                next() * 80.0,
                5.0 + next() * 25.0,
            ));
        }
        let order = group_colors(&items, 0.5);
        assert!(is_permutation(&order, items.len()));
        let rank: Vec<usize> = {
            let mut r = vec![0; items.len()];
            for (pos, &i) in order.iter().enumerate() {
                r[i] = pos;
            }
            r
        };
        for j in 0..items.len() {
            for i in 0..j {
                if touches(&items[i], &items[j], 0.5) {
                    assert!(rank[i] < rank[j], "{i} and {j} overlap but swapped");
                }
            }
        }
        let identity: Vec<usize> = (0..items.len()).collect();
        assert!(color_changes(&items, &order) <= color_changes(&items, &identity));
    }

    #[test]
    fn a_margin_makes_near_misses_count_as_overlap() {
        // Boxes 1 mm apart: free to swap with a 0.5 margin, ordered with a 2 mm margin.
        let items = [
            item(1, 0.0, 0.0, 10.0),
            item(2, 11.0, 0.0, 10.0),
            item(1, 22.0, 0.0, 10.0),
        ];
        assert_eq!(color_changes(&items, &group_colors(&items, 0.5)), 1);
        assert_eq!(group_colors(&items, 2.0), vec![0, 1, 2]);
    }

    #[test]
    fn unknown_extents_stay_put_and_empty_input_is_fine() {
        let unknown = Item {
            color: 2,
            bbox: None,
        };
        let items = [item(1, 0.0, 0.0, 5.0), unknown, item(1, 100.0, 0.0, 5.0)];
        assert_eq!(group_colors(&items, 1.0), vec![0, 1, 2]);
        assert!(group_colors(&[], 1.0).is_empty());
    }
}
