//! Nested cube sampled in the direction of the WGS84 geodetic normal.
use crate::geo::*;
use bevy_math::DVec3;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub const N: usize = 32;
pub const SIDE: usize = N + 1;
pub const POINTS: usize = SIDE * SIDE;
const BASE: &[u8] = include_bytes!("../assets/base.tiles");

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
        let mut p = self.direction(N / 2, N / 2);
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
            let saved = p[axis];
            p[axis] = sign as f64 * (1. + 1. / n as f64);
            let other = Self::at(p, self.level);
            p[axis] = saved;
            other
        })
    }
}

pub fn position(up: DVec3, height: f64) -> DVec3 {
    let axes = DVec3::new(WGS84.a, WGS84.a, WGS84.b);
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

pub struct Tile {
    pub rocks: Vec<crate::rocks::Rock>,
    pub points: Box<[DVec3]>,
    pub visibility: Box<[f32]>,
}

impl Tile {
    fn decode(key: Key, data: &[u8]) -> io::Result<Self> {
        let mut raw = [0u8; POINTS * 2];
        if !data.is_empty() {
            flate2::read::ZlibDecoder::new(data).read_exact(&mut raw)?;
        }
        let mut points = Vec::with_capacity(POINTS);
        for (i, bytes) in raw.as_chunks::<2>().0.iter().enumerate() {
            let q = u16::from_le_bytes(*bytes);
            let h = f64::from(q.min(60000)) * 0.1 + f64::from(q.saturating_sub(60000));
            points.push(position(key.direction(i % SIDE, i / SIDE), h));
        }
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
        Ok(Self {
            rocks: if key.level == 20 {
                crate::rocks::scatter(&points, key.x, key.y)
            } else {
                Vec::new()
            },
            points: points.into_boxed_slice(),
            visibility: visibility.into_boxed_slice(),
        })
    }

    // Intersect the local vertical with the exact triangles sent to Metal.
    // Work in metres relative to the query, including ellipsoid curvature.
    pub fn ground(&self, site: Site, indices: &[u32]) -> Option<f64> {
        let [east, north, up] = site.enu();
        let origin = Site { h: 0., ..site }.ecef(WGS84);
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
                return Some(((a * u + b * v + c * w).dot(up) / area).max(0.));
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub error: f64,
    pub low: f64,
    pub high: f64,
    offset: u64,
    size: usize,
    crc: u32,
}

pub type Index = HashMap<Key, Entry>;

fn index(mut reader: impl Read) -> io::Result<Index> {
    let invalid = || io::Error::other("invalid APS3 index");
    let mut header = [0; 12];
    reader.read_exact(&mut header)?;
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
    let len = word(&header[4..8]) as usize;
    if &header[..4] != b"APS3" || len > 16 * 1024 * 1024 || !len.is_multiple_of(28) {
        return Err(invalid());
    }
    let mut data = vec![0; len];
    reader.read_exact(&mut data)?;
    if crc32fast::hash(&data) != word(&header[8..]) {
        return Err(invalid());
    }
    let mut map = HashMap::with_capacity(len / 28);
    let mut offset = 12 + len as u64;
    for row in data.as_chunks::<28>().0 {
        let key = Key {
            face: row[0],
            level: row[1],
            x: word(&row[2..6]),
            y: word(&row[6..10]),
        };
        let real = |i| f32::from_bits(word(&row[i..i + 4])) as f64;
        let size = u16::from_le_bytes(row[22..24].try_into().unwrap()) as usize;
        if key.face >= 6 || key.level > 20 || key.x.max(key.y) >= 1 << key.level || size > 4096 {
            return Err(invalid());
        }
        map.insert(
            key,
            Entry {
                error: real(10),
                low: real(14),
                high: real(18),
                offset,
                size,
                crc: word(&row[24..]),
            },
        );
        offset += size as u64;
    }
    Ok(map)
}

pub struct Source {
    pub entries: Index,
    detail: Option<File>,
}

impl Source {
    pub fn open(path: Option<&Path>) -> Self {
        let mut entries = index(BASE).expect("embedded base");
        let detail = path.and_then(|path| {
            match File::open(path).and_then(|mut f| index(&mut f).map(|idx| (f, idx))) {
                Ok((file, idx)) if idx.keys().all(|k| k.level > 9) => {
                    entries.extend(idx);
                    Some(file)
                }
                _ => {
                    eprintln!(
                        "{} unavailable or invalid, using base terrain",
                        path.display()
                    );
                    None
                }
            }
        });
        Self { entries, detail }
    }

    pub fn read(&mut self, key: Key) -> io::Result<Tile> {
        let e = self.entries.get(&key).ok_or(io::ErrorKind::NotFound)?;
        let mut block = [0; 4096];
        let data = if key.level > 9 {
            let file = self.detail.as_mut().ok_or(io::ErrorKind::NotFound)?;
            file.seek(SeekFrom::Start(e.offset))?;
            file.read_exact(&mut block[..e.size])?;
            &block[..e.size]
        } else {
            &BASE[e.offset as usize..][..e.size]
        };
        if crc32fast::hash(data) != e.crc {
            return Err(io::Error::other("terrain CRC mismatch"));
        }
        Tile::decode(key, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn pack_crc_and_complete_siblings() {
        let detail = std::fs::read(crate::surface::detail_path()).unwrap();
        for bytes in [BASE, &detail] {
            let entries = index(bytes).unwrap();
            for (&key, e) in &entries {
                let block = &bytes[e.offset as usize..][..e.size];
                assert_eq!(crc32fast::hash(block), e.crc);
                if key.level > 0 {
                    assert!(
                        key.parent()
                            .children()
                            .iter()
                            .all(|k| entries.contains_key(k))
                    );
                }
            }
        }
    }
}
