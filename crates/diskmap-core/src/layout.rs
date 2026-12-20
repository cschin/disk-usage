//! Squarified treemap, ported from the page's JS in `archive/python/make_treemap.py`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }
    pub fn area(&self) -> f64 {
        self.w * self.h
    }
    /// This rectangle as percentages of `outer`'s width and height, relative to its origin.
    pub fn percent_of(&self, outer: &Rect) -> Rect {
        Rect {
            x: 100.0 * (self.x - outer.x) / outer.w,
            y: 100.0 * (self.y - outer.y) / outer.h,
            w: 100.0 * self.w / outer.w,
            h: 100.0 * self.h / outer.h,
        }
    }
}

/// Worst aspect ratio of a row of areas laid along a side of length `side`.
fn worst(row: &[f64], side: f64) -> f64 {
    let s: f64 = row.iter().sum();
    let mx = row.iter().cloned().fold(f64::MIN, f64::max);
    let mn = row.iter().cloned().fold(f64::MAX, f64::min);
    (side * side * mx / (s * s)).max(s * s / (side * side * mn))
}

/// Lay `sizes` (largest first, for good shapes) into `r`. Returns `(index, rect)`
/// for every positive size; zero sizes get no tile. Areas are proportional to sizes
/// and fill `r` exactly (up to rounding).
pub fn squarify(sizes: &[u64], r: Rect) -> Vec<(usize, Rect)> {
    let total: f64 = sizes.iter().map(|&s| s as f64).sum();
    if total <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
        return Vec::new();
    }
    let scale = r.w * r.h / total;
    let items: Vec<(usize, f64)> =
        sizes.iter().enumerate().filter(|(_, &s)| s > 0).map(|(i, &s)| (i, s as f64 * scale)).collect();
    let (mut x, mut y, mut w, mut h) = (r.x, r.y, r.w, r.h);
    let mut out = Vec::with_capacity(items.len());
    let mut start = 0;
    while start < items.len() {
        let short = w.min(h);
        let mut end = start + 1;
        let mut areas: Vec<f64> = vec![items[start].1];
        let mut best = worst(&areas, short);
        while end < items.len() {
            areas.push(items[end].1);
            let wv = worst(&areas, short);
            if wv > best {
                areas.pop();
                break;
            }
            best = wv;
            end += 1;
        }
        let last_row = end == items.len();
        let sum: f64 = areas.iter().sum();
        // The last row takes all that is left, so the tiles fill r exactly.
        let thick = if last_row { if w >= h { w } else { h } } else { sum / short };
        let mut off = 0.0;
        for (k, &(i, a)) in items[start..end].iter().enumerate() {
            let len = if last_row && k == end - start - 1 { short - off } else { a / thick };
            out.push((i, if w >= h { Rect::new(x, y + off, thick, len) } else { Rect::new(x + off, y, len, thick) }));
            off += len;
        }
        if w >= h {
            x += thick;
            w -= thick;
        } else {
            y += thick;
            h -= thick;
        }
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic generator (xorshift64*), so the test needs no crate.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545F4914F6CDD1D)
        }
    }

    fn overlap(a: &Rect, b: &Rect) -> f64 {
        let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
    }

    fn check(sizes: &[u64], r: Rect) {
        let tiles = squarify(sizes, r);
        let total: u64 = sizes.iter().sum();
        let positive = sizes.iter().filter(|&&s| s > 0).count();
        assert_eq!(tiles.len(), positive, "one tile per positive size");
        let eps = 1e-9 * r.area();
        let mut sum = 0.0;
        for (i, t) in &tiles {
            let want = sizes[*i] as f64 / total as f64 * r.area();
            assert!((t.area() - want).abs() <= eps.max(1e-9 * want), "area of {i}: {} vs {want}", t.area());
            assert!(t.w > 0.0 && t.h > 0.0, "no zero-area tile");
            let tol = 1e-9 * (r.w + r.h);
            assert!(t.x >= r.x - tol && t.y >= r.y - tol, "inside");
            assert!(t.x + t.w <= r.x + r.w + tol && t.y + t.h <= r.y + r.h + tol, "inside");
            sum += t.area();
        }
        assert!((sum - r.area()).abs() <= eps, "fills the box: {sum} vs {}", r.area());
        for a in 0..tiles.len() {
            for b in a + 1..tiles.len() {
                assert!(overlap(&tiles[a].1, &tiles[b].1) <= eps, "tiles {a} and {b} overlap");
            }
        }
    }

    #[test]
    fn known_answers() {
        // Two equal halves of a 2x1 box: side by side.
        let t = squarify(&[1, 1], Rect::new(0.0, 0.0, 2.0, 1.0));
        assert_eq!(t, vec![(0, Rect::new(0.0, 0.0, 1.0, 1.0)), (1, Rect::new(1.0, 0.0, 1.0, 1.0))]);
        // One item fills the box.
        assert_eq!(squarify(&[7], Rect::new(1.0, 2.0, 3.0, 4.0)), vec![(0, Rect::new(1.0, 2.0, 3.0, 4.0))]);
        // Zeros get no tile; empty or degenerate input gives nothing.
        assert_eq!(squarify(&[0, 5, 0], Rect::new(0.0, 0.0, 1.0, 1.0)).len(), 1);
        assert!(squarify(&[], Rect::new(0.0, 0.0, 1.0, 1.0)).is_empty());
        assert!(squarify(&[1], Rect::new(0.0, 0.0, 0.0, 1.0)).is_empty());
    }

    #[test]
    fn properties_on_random_inputs() {
        let mut rng = Rng(0x9E3779B97F4A7C15);
        for _ in 0..500 {
            let n = 1 + (rng.next() % 40) as usize;
            let mut sizes: Vec<u64> = (0..n).map(|_| {
                let mag = rng.next() % 40; // 1 B .. 1 TiB, heavy-tailed like disks
                1 + rng.next() % (1u64 << mag).max(1)
            }).collect();
            if rng.next() % 4 == 0 {
                sizes.push(0);
            }
            sizes.sort_by(|a, b| b.cmp(a));
            let w = 1.0 + (rng.next() % 2000) as f64;
            let h = 1.0 + (rng.next() % 2000) as f64;
            check(&sizes, Rect::new(3.0, 40.0, w, h));
        }
    }

    #[test]
    fn percent_of() {
        let outer = Rect::new(10.0, 20.0, 200.0, 100.0);
        let p = Rect::new(60.0, 45.0, 50.0, 25.0).percent_of(&outer);
        assert_eq!(p, Rect::new(25.0, 25.0, 25.0, 25.0));
    }
}
