//! Read-only APS3 source. Empty blocks encode zero elevation.
use crate::{geo::Ellipsoid, tiles::*};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    os::unix::fs::FileExt,
    path::Path,
};

impl Tile {
    fn decode(shape: Ellipsoid, key: Key, data: &[u8]) -> io::Result<Self> {
        let mut raw = [0u8; POINTS * 2];
        if !data.is_empty() {
            flate2::read::ZlibDecoder::new(data).read_exact(&mut raw)?;
        }
        let mut points = Vec::with_capacity(POINTS);
        for (i, bytes) in raw.as_chunks::<2>().0.iter().enumerate() {
            let q = u16::from_le_bytes(*bytes);
            let h = f64::from(q.min(60000)) * 0.1 + f64::from(q.saturating_sub(60000));
            points.push(position(shape, key.direction(i % SIDE, i / SIDE), h));
        }
        Ok(Self::build(points, key, key.level == 20))
    }
}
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
        if ![real(10), real(14), real(18)].iter().all(|x| x.is_finite())
            || real(10) < 0.
            || real(14) > real(18)
        {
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

pub struct Aps3 {
    base: &'static [u8],
    shape: Ellipsoid,
    pub entries: Index,
    detail: Option<File>,
}

impl Aps3 {
    pub fn open(base: &'static [u8], shape: Ellipsoid, path: Option<&Path>) -> Self {
        let mut entries = index(base).expect("embedded base");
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
        Self {
            base,
            entries,
            detail,
            shape,
        }
    }
}
impl TileSource for Aps3 {
    fn summary(&self, key: Key) -> Option<Summary> {
        let e = self.entries.get(&key)?;
        Some(Summary {
            low: e.low,
            high: e.high,
            error: e.error,
            branch: self.entries.contains_key(&key.children()[0]),
        })
    }
    fn read(&self, key: Key) -> io::Result<Tile> {
        let e = self.entries.get(&key).ok_or(io::ErrorKind::NotFound)?;
        let mut block = [0; 4096];
        let data = if key.level > 9 {
            let file = self.detail.as_ref().ok_or(io::ErrorKind::NotFound)?;
            file.read_exact_at(&mut block[..e.size], e.offset)?;
            &block[..e.size]
        } else {
            &self.base[e.offset as usize..][..e.size]
        };
        if crc32fast::hash(data) != e.crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "terrain CRC mismatch",
            ));
        }
        Tile::decode(self.shape, key, data)
    }
}

#[cfg(all(test, feature = "earth-data"))]
mod tests {
    use super::*;
    #[test]
    fn pack_crc_and_complete_siblings() {
        let detail = std::fs::read(crate::bodies::detail_path()).unwrap();
        for bytes in [crate::earth::BASE, &detail] {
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
