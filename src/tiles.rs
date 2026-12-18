//! Nested cube sampled in the direction of the geodetic normal.
use crate::geo::*;
use bevy_math::DVec3;
use std::io;
pub const N: usize = 32;
pub const SIDE: usize = N + 1;
pub const POINTS: usize = SIDE * SIDE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct Key {
    pub face: u8,
    pub level: u8,
    pub x: u32,
    pub y: u32,
}

impl Key {
    pub fn root(face: u8) -> Self {
        Self {
            face,
            level: 0,
            x: 0,
            y: 0,
        }
    }

    pub fn children(self) -> [Self; 4] {
        [0, 1, 2, 3].map(|i| Self {
            level: self.level + 1,
            x: 2 * self.x + i % 2,
            y: 2 * self.y + i / 2,
            ..self
        })
    }

    pub fn parent(self) -> Self {
        Self {
            level: self.level - 1,
            x: self.x / 2,
            y: self.y / 2,
            ..self
        }
    }

    pub fn direction(self, i: usize, j: usize) -> DVec3 {
        // All grid coordinates are dyadic, including on adjacent faces.
        let step = 2. / ((N as u32) << self.level) as f64;
        let mut a = [
            1. - 2. * (self.face % 2) as f64,
            (self.x as usize * N + i) as f64 * step - 1.,
            (self.y as usize * N + j) as f64 * step - 1.,
        ];
        a.rotate_right((self.face / 2) as usize);
        DVec3::from_array(a)
    }

    pub fn at(up: DVec3, level: u8) -> Self {
        let k = up.abs().max_position();
        let n = 1 << level;
        let coord = |a| (((up[a] / up[k].abs() + 1.) * (n as f64 * 0.5)) as u32).min(n - 1);
        Self {
            face: 2 * k as u8 + u8::from(up[k] < 0.),
            level,
            x: coord((k + 1) % 3),
            y: coord((k + 2) % 3),
        }
    }

    // Left, right, bottom, top. Step half a cell beyond the edge. Gnomonic
    // reprojection moves the other coordinate by strictly less than half a cell.
    pub fn neighbors(self) -> [Self; 4] {
        let n = 1 << self.level;
        let k = (self.face / 2) as usize;
        [0, 1, 2, 3].map(|edge| {
            let mut key = self;
            let i = if edge < 2 { &mut key.x } else { &mut key.y };
            let sign = if edge % 2 == 0 { -1 } else { 1 };
            if let Some(next) = i.checked_add_signed(sign).filter(|&v| v < n) {
                *i = next;
                return key;
            }
            let axis = (k + 1 + edge / 2) % 3;
            let mut p = self.direction(N / 2, N / 2);
            p[axis] = sign as f64 * (1. + 1. / n as f64);
            Self::at(p, self.level)
        })
    }
}

pub fn position(shape: Ellipsoid, up: DVec3, height: f64) -> DVec3 {
    let axes = DVec3::new(shape.a, shape.a, shape.b);
    let normal = up.normalize();
    axes * axes * normal / (axes * normal).length() + height * normal
}

// Triangulate 2x2 blocks around their centre. On a coarse neighbor's edge,
// skip its missing midpoints. No T junctions, including at two-edge corners.
pub fn indices(mask: usize) -> Vec<u32> {
    let mut indices = Vec::with_capacity(N * N * 6);
    for j in (0..N).step_by(2) {
        for i in (0..N).step_by(2) {
            let a = j * SIDE + i;
            let center = a + SIDE + 1;
            for (start, step, collapse) in [
                (a, 1, j == 0 && mask & 4 != 0),
                (a + 2, SIDE, i == N - 2 && mask & 2 != 0),
                (a + 2 * SIDE, 1, j == N - 2 && mask & 8 != 0),
                (a, SIDE, i == 0 && mask & 1 != 0),
            ] {
                let stride = if collapse { 2 } else { 1 };
                for s in (0..2).step_by(stride) {
                    indices.extend([
                        center as u32,
                        (start + s * step) as u32,
                        (start + (s + stride) * step) as u32,
                    ]);
                }
            }
        }
    }
    indices
}

#[derive(Clone)]
pub struct Tile {
    pub points: Box<[DVec3]>,
    pub visibility: Box<[f32]>,
}

impl Tile {
    pub fn build(points: Vec<DVec3>, key: Key) -> Self {
        let mut visibility = vec![1.; POINTS];
        if key.level >= 14 {
            for i in 0..POINTS {
                let up = points[i].normalize();
                let mut sum = 0.;
                for (k, stride) in [(i % SIDE, 1), (i / SIDE, SIDE)] {
                    for (limit, step) in [(k, -stride.cast_signed()), (N - k, stride.cast_signed())]
                    {
                        let mut slope = 0f64;
                        for d in [1, 4, 12] {
                            if d <= limit {
                                let other = i.wrapping_add_signed(d as isize * step);
                                slope = slope.max((points[other] - points[i]).normalize().dot(up));
                            }
                        }
                        sum += slope;
                    }
                }
                visibility[i] = (1. - sum * 0.32).max(0.22) as f32;
            }
        }
        Self {
            points: points.into_boxed_slice(),
            visibility: visibility.into_boxed_slice(),
        }
    }

    // Two-sided Möller–Trumbore. The stitch patterns use both windings.
    pub fn trace(&self, eye: DVec3, ray: DVec3, indices: &[u32], nearest: &mut f64) {
        for &[i, j, k] in indices.as_chunks::<3>().0 {
            let a = self.points[i as usize];
            let ab = self.points[j as usize] - a;
            let ac = self.points[k as usize] - a;
            let p = ray.cross(ac);
            let det = ab.dot(p);
            if det.abs() < 1e-14 {
                continue;
            }
            let delta = eye - a;
            let u = delta.dot(p) / det;
            if !(-1e-9..=1. + 1e-9).contains(&u) {
                continue;
            }
            let q = delta.cross(ab);
            let v = ray.dot(q) / det;
            if v < -1e-9 || u + v > 1. + 1e-9 {
                continue;
            }
            let t = ac.dot(q) / det;
            if t > 0. && t < *nearest {
                *nearest = t;
            }
        }
    }

    // Intersect the local vertical with the exact triangles sent to Metal.
    // Work in metres relative to the query, including ellipsoid curvature.
    pub fn ground(&self, shape: Ellipsoid, site: Site, indices: &[u32]) -> Option<(f64, DVec3)> {
        let [east, north, up] = site.enu();
        let origin = Site { h: 0., ..site }.ecef(shape);
        for &[i, j, k] in indices.as_chunks::<3>().0 {
            let a = self.points[i as usize] - origin;
            let b = self.points[j as usize] - origin;
            let c = self.points[k as usize] - origin;
            let x = [a.dot(east), b.dot(east), c.dot(east)];
            if x.iter().all(|&v| v > 1e-7) || x.iter().all(|&v| v < -1e-7) {
                continue;
            }
            let y = [a.dot(north), b.dot(north), c.dot(north)];
            let cross = |i: usize, j: usize| x[i] * y[j] - x[j] * y[i];
            let (u, v, w) = (cross(1, 2), cross(2, 0), cross(0, 1));
            let area = u + v + w;
            if [u, v, w].iter().all(|q| q / area >= -1e-8) {
                let normal = (b - a).cross(c - a).normalize();
                return Some((
                    (a * u + b * v + c * w).dot(up) / area,
                    normal * normal.dot(up).signum(),
                ));
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
pub struct Summary {
    pub error: f64,
    pub low: f64,
    pub high: f64,
    pub branch: bool,
}

#[derive(Clone, Copy)]
pub struct Region {
    pub bounds: [f64; 4],
    pub fade: f64,
}
impl Region {
    pub fn margin(self, site: Site) -> f64 {
        let [w, s, e, n] = self.bounds;
        let (x, y) = (site.lon.to_degrees(), site.lat.to_degrees());
        (x - w).min(e - x).min(y - s).min(n - y)
    }
}

pub trait TileSource: Send + Sync + 'static {
    fn region(&self) -> Option<Region> {
        None
    }
    // None means no coverage. A covered zero-height tile is still readable.
    fn summary(&self, key: Key) -> Option<Summary>;
    fn read(&self, key: Key) -> io::Result<Tile>;

    fn fetch(
        self: std::sync::Arc<Self>,
        key: Key,
        _cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> io::Result<crate::stream::Work> {
        Ok(crate::stream::Work::Local(Box::new(move || {
            let [a, b, c, d] = key.children();
            let summary = |k| self.summary(k).ok_or(io::ErrorKind::NotFound);
            Ok(crate::stream::Group {
                tiles: [self.read(a)?, self.read(b)?, self.read(c)?, self.read(d)?],
                summaries: [summary(a)?, summary(b)?, summary(c)?, summary(d)?],
                _pin: None,
            })
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn all_stitch_patterns_cover_the_square_once() {
        for mask in 0..16 {
            let mut area = 0;
            let mut counts = HashMap::new();
            for &[a, b, c] in indices(mask).as_chunks::<3>().0 {
                let [(x, y), (u, v), (s, t)] = [a, b, c].map(|i| {
                    assert!((i as usize) < POINTS);
                    (i as i32 % SIDE as i32, i as i32 / SIDE as i32)
                });
                let twice = ((u - x) * (t - y) - (s - x) * (v - y)).abs();
                assert!(twice > 0);
                area += twice;
                for [a, b] in [[a, b], [b, c], [c, a]] {
                    *counts.entry((a.min(b), a.max(b))).or_insert(0) += 1;
                }
            }
            assert_eq!(area, 2 * (N * N) as i32);
            assert_eq!(
                counts.values().filter(|&&v| v == 1).count(),
                4 * N - mask.count_ones() as usize * N / 2
            );
            assert!(counts.values().all(|&v| v <= 2));
        }
    }
}
