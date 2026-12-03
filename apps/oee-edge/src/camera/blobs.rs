//! Connected components of a foreground mask (8-connectivity, two passes with union-find), with area,
//! bounding box and centroid.

use super::frame::Mask;

#[derive(Debug, Clone, PartialEq)]
pub struct Blob {
    /// Pixels.
    pub area: usize,
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
    pub cx: f64,
    pub cy: f64,
}

impl Blob {
    pub fn width(&self) -> usize {
        self.x1 - self.x0 + 1
    }

    pub fn height(&self) -> usize {
        self.y1 - self.y0 + 1
    }

    /// Longest over shortest bounding-box side.
    pub fn aspect(&self) -> f64 {
        let (a, b) = (self.width() as f64, self.height() as f64);
        a.max(b) / a.min(b)
    }
}

fn find(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        let p = parent[i as usize];
        parent[i as usize] = parent[p as usize];
        i = p;
    }
    i
}

fn union(parent: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        parent[hi as usize] = lo;
    }
}

/// All components of `mask`, in order of their first pixel (row-major).
pub fn components(mask: &Mask) -> Vec<Blob> {
    let (w, h) = (mask.w, mask.h);
    let mut labels = vec![0u32; w * h];
    // parent[0] is unused (0 = background).
    let mut parent: Vec<u32> = vec![0];
    for y in 0..h {
        for x in 0..w {
            if !mask.m[y * w + x] {
                continue;
            }
            // Already-labelled neighbours: W, NW, N, NE.
            let mut nb = [0u32; 4];
            if x > 0 {
                nb[0] = labels[y * w + x - 1];
            }
            if y > 0 {
                let up = (y - 1) * w;
                if x > 0 {
                    nb[1] = labels[up + x - 1];
                }
                nb[2] = labels[up + x];
                if x + 1 < w {
                    nb[3] = labels[up + x + 1];
                }
            }
            let first = nb.iter().copied().find(|&l| l != 0);
            let l = match first {
                Some(l) => {
                    for &o in &nb {
                        if o != 0 && o != l {
                            union(&mut parent, l, o);
                        }
                    }
                    l
                }
                None => {
                    let l = parent.len() as u32;
                    parent.push(l);
                    l
                }
            };
            labels[y * w + x] = l;
        }
    }
    // Second pass: resolve labels and gather statistics per root.
    let mut index = vec![usize::MAX; parent.len()];
    let mut acc: Vec<(usize, usize, usize, usize, usize, f64, f64)> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let l = labels[y * w + x];
            if l == 0 {
                continue;
            }
            let r = find(&mut parent, l) as usize;
            if index[r] == usize::MAX {
                index[r] = acc.len();
                acc.push((0, x, y, x, y, 0.0, 0.0));
            }
            let a = &mut acc[index[r]];
            a.0 += 1;
            a.1 = a.1.min(x);
            a.2 = a.2.min(y);
            a.3 = a.3.max(x);
            a.4 = a.4.max(y);
            a.5 += x as f64;
            a.6 += y as f64;
        }
    }
    acc.into_iter()
        .map(|(area, x0, y0, x1, y1, sx, sy)| Blob {
            area,
            x0,
            y0,
            x1,
            y1,
            cx: sx / area as f64,
            cy: sy / area as f64,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(rows: &[&str]) -> Mask {
        let w = rows[0].len();
        Mask {
            w,
            h: rows.len(),
            m: rows
                .iter()
                .flat_map(|r| r.bytes().map(|b| b == b'#'))
                .collect(),
        }
    }

    #[test]
    fn eight_connected_shapes_are_one_blob() {
        let m = mask(&[
            "#.....##", //
            ".#....##", //
            "..#.....", //
            "#.#...#.", //
            "###..#..", //
        ]);
        let b = components(&m);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].area, 8); // the diagonal and the U joined through it
        assert_eq!((b[0].x0, b[0].y0, b[0].x1, b[0].y1), (0, 0, 2, 4));
        assert_eq!(b[1].area, 4);
        assert_eq!((b[1].cx, b[1].cy), (6.5, 0.5));
        assert_eq!(b[2].area, 2);
    }
}
