//! APS4 little-endian sparse quadtree. The root directory is six records.
//! Each covered branch points at exactly four checked records in child
//! order. Nothing downstream of a bad page can enter the cut.
use crate::{cache::Cache, earth::Options, geo::Ellipsoid, stream::*, tiles::*};
use std::{
    fs::File,
    io::{self, ErrorKind, Read},
    os::unix::fs::FileExt,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const ROW: usize = 40;
const HEADER: u64 = 16;
pub(crate) fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid APS4 data")
}
pub(crate) fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}
fn matches_layer(header: &[u8], layer: &[u8], version: u32) -> bool {
    header.len() == HEADER as usize
        && &header[..4] == b"APS4"
        && word(&header[4..]) == version
        && &header[8..12] == layer
}
pub(crate) fn file(path: &Path, layer: &[u8], version: u32) -> io::Result<(File, u32)> {
    let f = File::open(path)?;
    let mut header = [0; 16];
    f.read_exact_at(&mut header, 0)?;
    if !matches_layer(&header, layer, version) {
        return Err(invalid());
    }
    Ok((f, word(&header[12..])))
}
pub(crate) fn checked(f: &File, offset: u64, len: usize, crc: u32) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    f.read_exact_at(&mut bytes, offset)?;
    if crc32fast::hash(&bytes) != crc {
        return Err(invalid());
    }
    Ok(bytes)
}

#[derive(Clone, Copy)]
struct Entry {
    summary: Summary,
    offset: u64,
    len: usize,
    crc: u32,
    page: u64,
    check: u32,
}
fn directory<const K: usize>(data: &[u8], level: u8, detail: bool) -> io::Result<[Entry; K]> {
    let mut entries = Vec::with_capacity(K);
    for row in data.as_chunks::<ROW>().0 {
        let real = |i| f32::from_bits(word(&row[i..])) as f64;
        let long = |i: usize| u64::from_le_bytes(row[i..i + 8].try_into().unwrap());
        let (error, low, high) = (real(0), real(4), real(8));
        let (offset, len, page) = (long(12), word(&row[20..]) as usize, long(28));
        // Page offset is u64 followed by its CRC.
        if !(0. ..=100000.).contains(&error)
            || !(-20000. ..=20000.).contains(&low)
            || !(low..=20000.).contains(&high)
            || offset < HEADER
            || len > 8192
            || offset.checked_add(len as u64).is_none()
            || (page != 0 && (page < HEADER || level >= 20))
        {
            return Err(invalid());
        }
        entries.push(Entry {
            summary: Summary {
                error,
                low,
                high,
                branch: page != 0 && (detail || level < 8),
            },
            offset,
            len,
            crc: word(&row[24..]),
            page,
            check: word(&row[36..]),
        });
    }
    entries.try_into().map_err(|_| invalid())
}

pub(crate) fn decompress(data: &[u8], len: usize) -> io::Result<Vec<u8>> {
    let mut raw = vec![0; len + 1];
    let mut decoder = flate2::Decompress::new(true);
    if decoder
        .decompress(data, &mut raw, flate2::FlushDecompress::Finish)
        .map_err(|_| invalid())?
        != flate2::Status::StreamEnd
        || decoder.total_out() != len as u64
        || decoder.total_in() != data.len() as u64
    {
        return Err(invalid());
    }
    raw.pop();
    Ok(raw)
}

pub fn world(path: &Path, version: u32) -> io::Result<Vec<u8>> {
    let (f, _) = file(path, b"RGBA", version)?;
    let mut offset = HEADER;
    let mut maps = Vec::new();
    for level in 0..11 {
        let mut h = [0; 8];
        f.read_exact_at(&mut h, offset)?;
        let len = word(&h) as usize;
        let raw = (2700 >> level) * (1350 >> level) * 4;
        if len > raw + 65536 {
            return Err(invalid());
        }
        let data = checked(&f, offset + 8, len, word(&h[4..]))?;
        maps.extend(decompress(&data, raw)?);
        offset += 8 + len as u64;
    }
    Ok(maps)
}

fn grid_summary(base: Option<&crate::earth::BaseGrid>, key: Key, mut summary: Summary) -> Summary {
    if let Some(grid) = base.and_then(|g| g.get(&key)) {
        for &q in grid {
            summary.low = summary.low.min(q as f64 * 0.1);
            summary.high = summary.high.max(q as f64 * 0.1);
        }
        // The directory error was measured against the regional samples.
        summary.error = summary.error.max(summary.high - summary.low);
    }
    summary
}
fn decode_grid(
    base: Option<&crate::earth::BaseGrid>,
    shape: Ellipsoid,
    key: Key,
    data: &[u8],
) -> io::Result<Tile> {
    let Some(grid) = base.and_then(|g| g.get(&key)) else {
        return decode(shape, key, data);
    };
    let points = grid
        .iter()
        .enumerate()
        .map(|(i, &q)| position(shape, key.direction(i % SIDE, i / SIDE), q as f64 * 0.1))
        .collect();
    Ok(Tile::build(points, key))
}

fn decode(shape: Ellipsoid, key: Key, data: &[u8]) -> io::Result<Tile> {
    let raw = if data.is_empty() {
        vec![0; POINTS * 4]
    } else {
        decompress(data, POINTS * 4)?
    };
    let mut points = Vec::with_capacity(POINTS);
    for i in 0..POINTS {
        let q = i32::from_le_bytes(std::array::from_fn(|j| raw[j * POINTS + i]));
        if !(-200000..=200000).contains(&q) {
            return Err(invalid());
        }
        points.push(position(
            shape,
            key.direction(i % SIDE, i / SIDE),
            q as f64 * 0.1,
        ));
    }
    Ok(Tile::build(points, key))
}

#[derive(Default)]
pub(crate) struct Network {
    client: OnceLock<Result<reqwest::blocking::Client, reqwest::Error>>,
    headers: Mutex<std::collections::HashMap<String, Option<Instant>>>,
    hits: AtomicU64,
    requests: AtomicU64,
    bytes: AtomicU64,
}
impl Network {
    pub(crate) fn verify(
        &self,
        url: &str,
        layer: &[u8],
        version: u32,
        directory_crc: u32,
    ) -> io::Result<()> {
        // This lock is only used by download workers. One header request
        // per file per source, and a CRC for every range even after that.
        let mut files = self.headers.lock().unwrap();
        match files.get(url) {
            Some(None) => return Ok(()),
            Some(Some(until)) if Instant::now() < *until => return Err(invalid()),
            _ => (),
        }
        let header = self.range(url, 0, HEADER as usize)?;
        if !matches_layer(&header, layer, version) || word(&header[12..]) != directory_crc {
            // Quarantine this file across all sibling requests, but
            // allow a repaired mirror to become usable after a revisit.
            files.insert(
                url.to_owned(),
                Some(Instant::now() + Duration::from_secs(2)),
            );
            return Err(invalid());
        }
        files.insert(url.to_owned(), None);
        Ok(())
    }
    pub(crate) fn range(&self, url: &str, start: u64, len: usize) -> io::Result<Vec<u8>> {
        let client = self
            .client
            .get_or_init(|| {
                reqwest::blocking::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(3))
                    .build()
            })
            .as_ref()
            .map_err(|_| io::ErrorKind::NotConnected)?;
        let end = start + len as u64 - 1;
        self.requests.fetch_add(1, Ordering::Relaxed);
        let response = client
            .get(url)
            .header("Range", format!("bytes={start}-{end}"))
            .send()
            .map_err(io::Error::other)?;
        if response.status() == 404 {
            return Err(ErrorKind::NotFound.into());
        }
        if response.status().is_server_error() || matches!(response.status().as_u16(), 408 | 429) {
            return Err(ErrorKind::WouldBlock.into());
        }
        let range = response
            .headers()
            .get("Content-Range")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if response.status() != 206
            || !range
                .strip_prefix(&format!("bytes {start}-{end}/"))
                .and_then(|size| size.parse::<u64>().ok())
                .is_some_and(|size| size > end)
            || response.content_length().is_some_and(|n| n != len as u64)
        {
            return Err(invalid());
        }
        let mut bytes = Vec::with_capacity(len);
        response.take(len as u64 + 1).read_to_end(&mut bytes)?;
        self.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        if bytes.len() != len {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(bytes)
    }
}

// Sparse extension to an installed DEM. Validate all replacement grids
// together before exposing any new edge. Below L8, a corrupt page or
// sibling leaves its verified regional parent in the cut.
struct Extension {
    data: File,
    roots: rustc_hash::FxHashMap<Key, (Entry, Tile)>,
    region: Region,
}

impl Extension {
    fn open(path: &Path, shape: Ellipsoid, version: u32) -> io::Result<Self> {
        let (data, crc) = file(path, b"HIM1", version)?;
        let mut size = [0; 4];
        data.read_exact_at(&mut size, HEADER)?;
        let len = word(&size) as usize;
        if !(86..=40 + 256 * (6 + ROW)).contains(&len) || !(len - 40).is_multiple_of(6 + ROW) {
            return Err(invalid());
        }
        let table = checked(&data, HEADER + 4, len, crc)?;
        let [west, south, east, north, fade] = std::array::from_fn(|i| {
            f64::from_le_bytes(table[i * 8..i * 8 + 8].try_into().unwrap())
        });
        if !(-180. ..east).contains(&west)
            || east > 180.
            || !(-90. ..north).contains(&south)
            || north > 90.
            || !(fade > 0. && 2. * fade <= (north - south).min(east - west))
        {
            return Err(invalid());
        }
        let mut roots = rustc_hash::FxHashMap::default();
        for record in table[40..].as_chunks::<{ 6 + ROW }>().0 {
            let key = Key {
                face: record[0],
                level: record[1],
                x: u16::from_le_bytes([record[2], record[3]]) as u32,
                y: u16::from_le_bytes([record[4], record[5]]) as u32,
            };
            if key.face >= 6 || key.level > 8 || key.x.max(key.y) >= 1 << key.level {
                return Err(invalid());
            }
            let [e] = directory(&record[6..], key.level, true)?;
            if (key.level == 8) != e.summary.branch || roots.contains_key(&key) {
                return Err(invalid());
            }
            let tile = decode(shape, key, &checked(&data, e.offset, e.len, e.crc)?)?;
            roots.insert(key, (e, tile));
        }
        Ok(Self {
            data,
            roots,
            region: Region {
                bounds: [west, south, east, north],
                fade,
            },
        })
    }

    fn entry(&self, key: Key) -> io::Result<Option<Entry>> {
        if key.level < 8 || key.level > 20 {
            return Ok(None);
        }
        let shift = key.level - 8;
        let root = Key {
            level: 8,
            x: key.x >> shift,
            y: key.y >> shift,
            ..key
        };
        let Some(&(mut e, _)) = self.roots.get(&root) else {
            return Ok(None);
        };
        for bit in (0..shift).rev() {
            let page = self.children(e, key.level - bit)?;
            e = page[(((key.y >> bit) & 1) * 2 + ((key.x >> bit) & 1)) as usize];
        }
        Ok(Some(e))
    }

    fn children(&self, e: Entry, level: u8) -> io::Result<[Entry; 4]> {
        if !e.summary.branch {
            return Err(ErrorKind::NotFound.into());
        }
        directory(&checked(&self.data, e.page, 4 * ROW, e.check)?, level, true)
    }

    fn summary(&self, k: Key, mut s: Summary) -> Summary {
        if let Some((e, _)) = self.roots.get(&k) {
            if k.level == 8 {
                return e.summary;
            }
            s.low = s.low.min(e.summary.low);
            s.high = s.high.max(e.summary.high);
            s.error = s.error.max(s.high - s.low);
        }
        s
    }
}

pub struct Aps4 {
    extension: Option<Arc<Extension>>,
    shape: Ellipsoid,
    roots: [Entry; 6],
    index: File,
    version: u32,
    detail: bool,
    base: Option<&'static crate::earth::BaseGrid>,
    options: Options,
    cache: Arc<Cache>,
    net: Arc<Network>,
}
impl Aps4 {
    pub fn open(
        shape: Ellipsoid,
        version: u32,
        detail: bool,
        options: &Options,
    ) -> io::Result<Self> {
        let extension = if detail {
            let path = options.assets.join("packs/himalaya/terrain.aps4");
            match Extension::open(&path, shape, version) {
                Ok(pack) => Some(Arc::new(pack)),
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                Err(e) => {
                    eprintln!("{}: {e}, using global terrain", path.display());
                    None
                }
            }
        } else {
            None
        };
        let detail = detail && options.regional;
        let (index, crc) = file(&options.assets.join("earth.aps4"), b"ROOT", version)?;
        let roots = directory(&checked(&index, HEADER, 6 * ROW, crc)?, 0, detail)?;
        for (face, entry) in roots.iter().enumerate() {
            let data = checked(&index, entry.offset, entry.len, entry.crc)?;
            decode(shape, Key::root(face as u8), &data)?;
        }
        Ok(Self {
            shape,
            version,
            extension,
            roots,
            index,
            detail,
            base: (!detail).then(|| crate::earth::base_grid(version)),
            options: options.clone(),
            cache: Cache::shared(options),
            net: Arc::default(),
        })
    }
    fn page(&self, e: Entry, level: u8) -> io::Result<[Entry; 4]> {
        if !e.summary.branch {
            return Err(ErrorKind::NotFound.into());
        }
        directory(
            &checked(&self.index, e.page, 4 * ROW, e.check)?,
            level,
            self.detail,
        )
    }
    fn entry(&self, key: Key) -> io::Result<Entry> {
        if key.face >= 6 || key.level > 20 || key.x.max(key.y) >= 1 << key.level {
            return Err(ErrorKind::NotFound.into());
        }
        let mut e = self.roots[key.face as usize];
        for l in 1..=key.level {
            let bit = key.level - l;
            e = self.page(e, l)?[(((key.y >> bit) & 1) * 2 + ((key.x >> bit) & 1)) as usize];
        }
        Ok(e)
    }
    fn layer(&self, key: Key) -> (String, [u8; 4]) {
        if key.level > 9 {
            ("detail.aps4".into(), *b"DETL")
        } else {
            (
                format!("face{}.aps4", key.face),
                [b'D', b'E', b'M', b'0' + key.face],
            )
        }
    }
}

impl TileSource for Aps4 {
    fn region(&self) -> Option<Region> {
        self.extension.as_ref().map(|p| p.region)
    }
    fn summary(&self, key: Key) -> Option<Summary> {
        if let Some(pack) = &self.extension {
            if let Some(entry) = pack.entry(key).ok()? {
                return Some(entry.summary);
            }
            if pack.roots.contains_key(&key) {
                return Some(pack.summary(key, self.entry(key).ok()?.summary));
            }
        }
        self.entry(key)
            .ok()
            .map(|e| grid_summary(self.base, key, e.summary))
    }
    fn read(&self, key: Key) -> io::Result<Tile> {
        if let Some(pack) = &self.extension {
            if let Some((_, tile)) = pack.roots.get(&key) {
                return Ok(tile.clone());
            }
            if let Some(e) = pack.entry(key)? {
                return decode(
                    self.shape,
                    key,
                    &checked(&pack.data, e.offset, e.len, e.crc)?,
                );
            }
        }
        let entry = self.entry(key)?;
        let read = |f: &File| checked(f, entry.offset, entry.len, entry.crc);
        let data = if key.level <= 6 {
            read(&self.index)?
        } else {
            let (name, id) = self.layer(key);
            read(&file(&self.options.layer_path(&name), &id, self.version)?.0)?
        };
        decode_grid(self.base, self.shape, key, &data)
    }
    fn fetch(self: Arc<Self>, key: Key, cancel: Arc<AtomicBool>) -> io::Result<Work> {
        if let Some(pack) = &self.extension
            && let Some(e) = pack.entry(key)?
        {
            let entries = pack.children(e, key.level + 1)?;
            let pack = pack.clone();
            let shape = self.shape;
            return Ok(Work::Local(Box::new(move || {
                let tile = |i: usize| {
                    let e = entries[i];
                    decode(
                        shape,
                        key.children()[i],
                        &checked(&pack.data, e.offset, e.len, e.crc)?,
                    )
                };
                Ok(Group {
                    tiles: [tile(0)?, tile(1)?, tile(2)?, tile(3)?],
                    summaries: entries.map(|e| e.summary),
                    _pin: None,
                })
            })));
        }
        let parent = self.entry(key)?;
        let entries = self.page(parent, key.level + 1)?;
        let start = entries[0].offset;
        let mut len = 0;
        for e in entries {
            if start + len as u64 != e.offset {
                return Err(invalid());
            }
            len += e.len;
        }
        let block = move |i: usize| {
            let e = entries[i];
            let at = (e.offset - start) as usize;
            at..at + e.len
        };
        let valid = move |data: &[u8]| {
            data.len() == len && (0..4).all(|i| crc32fast::hash(&data[block(i)]) == entries[i].crc)
        };
        let shape = self.shape;
        let base = self.base;
        let extension = self.extension.clone();
        let ready = move |bytes: Vec<u8>, pin: Option<Arc<()>>| -> Decode {
            let extension = extension.clone();
            Box::new(move || {
                let tile = |i| {
                    let k = key.children()[i];
                    if let Some((_, tile)) = extension.as_ref().and_then(|p| p.roots.get(&k)) {
                        return Ok(tile.clone());
                    }
                    decode_grid(base, shape, k, &bytes[block(i)])
                };
                Ok(Group {
                    tiles: [tile(0)?, tile(1)?, tile(2)?, tile(3)?],
                    summaries: std::array::from_fn(|i| {
                        let k = key.children()[i];
                        let s = grid_summary(base, k, entries[i].summary);
                        extension.as_ref().map_or(s, |p| p.summary(k, s))
                    }),
                    _pin: pin,
                })
            })
        };
        let local = |f: &File| {
            let mut data = vec![0; len];
            f.read_exact_at(&mut data, start)?;
            if !valid(&data) {
                return Err(invalid());
            }
            Ok(Work::Local(ready(data, None)))
        };
        if key.level < 6 {
            return local(&self.index);
        }
        let (name, id) = self.layer(key.children()[0]);
        let failure = match file(&self.options.layer_path(&name), &id, self.version)
            .and_then(|(f, _)| local(&f))
        {
            Ok(work) => return Ok(work),
            Err(e) => e,
        };
        // The checked page itself contains all information for an
        // all-zero sibling group. It needs no file or cache entry.
        if len == 0 && valid(&[]) {
            return Ok(Work::Local(ready(Vec::new(), None)));
        }
        let cache = self.cache.clone();
        let cache_key = format!(
            "aps4-earth-dem-{}-{}-{}-{}-{}-{:08x}.block",
            self.version, key.face, key.level, key.x, key.y, parent.check
        );
        if let Some((bytes, pin)) = cache.read(&cache_key, len, valid) {
            self.net.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Work::Local(ready(bytes, Some(pin))));
        }
        let Some(base) = &self.options.remote else {
            return Err(failure);
        };
        let url = format!("{}/{}/{}", base.trim_end_matches('/'), self.version, name);
        let net = self.net.clone();
        let version = self.version;
        Ok(Work::Download(Box::new(move || {
            net.verify(&url, &id, version, 0)?;
            if cancel.load(Ordering::Acquire) {
                return Err(ErrorKind::Interrupted.into());
            }
            let data = net.range(&url, start, len)?;
            if cancel.load(Ordering::Acquire) {
                return Err(ErrorKind::Interrupted.into());
            }
            if !valid(&data) {
                return Err(invalid());
            }
            let pin = cache.write(cache_key, &data).ok();
            Ok(ready(data, pin))
        })))
    }
}
impl Drop for Aps4 {
    fn drop(&mut self) {
        if self.options.stats {
            eprintln!(
                "APS4 cache_hits={} requests={} bytes={}",
                self.net.hits.load(Ordering::Relaxed),
                self.net.requests.load(Ordering::Relaxed),
                self.net.bytes.load(Ordering::Relaxed)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bodies::WGS84;
    use std::io::Write;

    #[test]
    fn signed_decimetres_and_strict_stream_length() {
        let raw: Vec<_> = (-13725_i32)
            .to_le_bytes()
            .into_iter()
            .flat_map(|byte| std::iter::repeat_n(byte, POINTS))
            .collect();
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&raw).unwrap();
        let mut data = enc.finish().unwrap();
        let key = Key::root(0);
        let tile = decode(WGS84, key, &data).unwrap();
        assert!((tile.points[POINTS / 2].x - WGS84.a + 1372.5).abs() < 1e-8);
        assert!(decode(WGS84, key, &data[..data.len() - 1]).is_err());
        data.push(0);
        assert!(decode(WGS84, key, &data).is_err());
        assert_eq!(
            decode(WGS84, key, &[]).unwrap().points[POINTS / 2].x,
            WGS84.a
        );
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn page_corruption_is_local_and_root_version_is_mandatory() {
        let original = Options::default();
        let version = crate::bodies::EARTH.layer.version;
        assert!(Aps4::open(WGS84, version + 1, false, &original).is_err());
        let source = Aps4::open(WGS84, version, false, &original).unwrap();
        assert_eq!(
            world(&original.assets.join("world.aps4"), version)
                .unwrap()
                .len(),
            (0..11)
                .map(|l| (2700 >> l) * (1350 >> l) * 4)
                .sum::<usize>()
        );
        let dir = std::env::temp_dir().join(format!("aps4-page-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let options = Options {
            assets: dir.clone(),
            ..original
        };
        let path = dir.join("earth.aps4");
        std::fs::copy(source.options.assets.join("earth.aps4"), &path).unwrap();
        let f = File::options().write(true).open(&path).unwrap();
        let mut byte = [0];
        let offset = source.roots[2].page;
        source.index.read_exact_at(&mut byte, offset).unwrap();
        f.write_all_at(&[byte[0] ^ 1], offset).unwrap();
        let pack = Arc::new(Aps4::open(WGS84, version, false, &options).unwrap());
        assert!(pack.summary(Key::root(2)).unwrap().branch);
        assert!(
            matches!(pack.clone().fetch(Key::root(2),Arc::default()),Err(e) if e.kind()==ErrorKind::InvalidData)
        );
        assert!(pack.fetch(Key::root(3), Arc::default()).is_ok());
        f.set_len(HEADER).unwrap();
        assert!(Aps4::open(WGS84, version, false, &options).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn extension_rejects_bad_roots_and_keeps_parent_on_sibling_damage() {
    use crate::bodies::{EARTH, WGS84};
    let path = Options::default()
        .assets
        .join("packs/himalaya/terrain.aps4");
    let version = EARTH.layer.version;
    let pack = Extension::open(&path, WGS84, version).unwrap();
    assert!(Extension::open(&path, WGS84, version + 1).is_err());
    let (&key, (parent, _)) = pack.roots.iter().find(|(k, _)| k.level == 8).unwrap();
    let child = pack.children(*parent, 9).unwrap()[2];
    let temp = std::env::temp_dir().join(format!("apsinaut-him1-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    let copy = temp.join("terrain.aps4");
    std::fs::copy(path, &copy).unwrap();
    let f = File::options().read(true).write(true).open(&copy).unwrap();
    let flip = |offset| {
        let mut byte = [0];
        f.read_exact_at(&mut byte, offset).unwrap();
        f.write_all_at(&[byte[0] ^ 1], offset).unwrap();
    };
    flip(child.offset);
    let mut source = Aps4::open(WGS84, version, true, &Options::default()).unwrap();
    source.extension = Some(Arc::new(Extension::open(&copy, WGS84, version).unwrap()));
    let source = Arc::new(source);
    let Work::Local(decode) = source.clone().fetch(key, Arc::default()).unwrap() else {
        panic!()
    };
    assert!(matches!(decode(),Err(e) if e.kind()==ErrorKind::InvalidData));
    assert!(source.read(key).is_ok());
    flip(parent.offset);
    assert!(Extension::open(&copy, WGS84, version).is_err());
    flip(parent.offset);
    flip(20);
    assert!(Extension::open(&copy, WGS84, version).is_err());
    std::fs::remove_dir_all(temp).unwrap();
}
