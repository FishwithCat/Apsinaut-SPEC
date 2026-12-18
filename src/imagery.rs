//! Sparse colour quadtree. The small installed directory is authoritative
//! even when every block in the corresponding pack is remote.
use crate::{
    aps4::{self, Network, invalid, word},
    cache::Cache,
    earth,
    geo::*,
};
use std::{
    fs::File,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub const LEVELS: usize = 4;
pub const PAGES: usize = 85; // 1 + 4 + 16 + 64
pub const WIDTHS: [u32; 3] = [288, 144, 72];
pub const PAGE_BYTES: usize = (288 * 288 + 144 * 144 + 72 * 72) * 4;
const RECORD: usize = 32 + PAGES * 16;

#[derive(Clone, Copy)]
pub struct Area {
    pub orbital: bool,
    pub west: f64,
    pub north: f64,
    pub span: f64,
    pub metres: f64,
}

impl Area {
    pub fn uv(self, p: Site) -> [f64; 2] {
        [
            (p.lon.to_degrees() - self.west).rem_euclid(360.) / self.span,
            (self.north - p.lat.to_degrees()) / self.span,
        ]
    }
    pub fn center(self, level: usize, x: usize, y: usize) -> Site {
        let step = self.span / (1 << level) as f64;
        Site {
            lon: (self.west + step * (x as f64 + 0.5)).to_radians(),
            lat: (self.north - step * (y as f64 + 0.5)).to_radians(),
            h: 0.,
        }
    }
}

struct Entry {
    offset: u64,
    len: usize,
    crc: u32,
}

struct Pack {
    orbital: bool,
    file: Option<File>,
    entries: Vec<Entry>,
    cache: Arc<Cache>,
    net: Network,
    version: u32,
    check: u32,
}
impl Pack {
    fn open(version: u32, orbital: bool) -> io::Result<(Vec<Area>, Self)> {
        let opt = earth::options();
        let (stem, kind, layer) = if orbital {
            ("packs/orbit/orbit", b"OMDX", b"BMNG")
        } else {
            ("imagery", b"IMDX", b"ORTH")
        };
        let path = opt.assets.join(stem);
        let (index, check) = aps4::file(&path.with_extension("idx"), kind, version)?;
        let len = index
            .metadata()?
            .len()
            .checked_sub(16)
            .ok_or_else(invalid)?;
        if len == 0 || len > 4096 * RECORD as u64 || !len.is_multiple_of(RECORD as u64) {
            return Err(invalid());
        }
        let directory = aps4::checked(&index, 16, len as usize, check)?;
        let mut areas = Vec::new();
        let mut entries = Vec::new();
        let mut offset = 16;
        for row in directory.as_chunks::<RECORD>().0 {
            let real = |i: usize| f64::from_le_bytes(row[i..i + 8].try_into().unwrap());
            let area = Area {
                orbital,
                west: real(0),
                north: real(8),
                span: real(16),
                metres: real(24),
            };
            if !(-181.0..=180.).contains(&area.west)
                || !(-90.0..=90.).contains(&area.north)
                || !(0.0001..=if orbital { 16. } else { 1. }).contains(&area.span)
                || area.north - area.span < -90.
                || !(0.1..=1000.).contains(&area.metres)
            {
                return Err(invalid());
            }
            areas.push(area);
            for r in row[32..].as_chunks::<16>().0 {
                let len = word(&r[8..]) as usize;
                if u64::from_le_bytes(r[..8].try_into().unwrap()) != offset
                    || !(1..=PAGE_BYTES + 1024).contains(&len)
                {
                    return Err(invalid());
                }
                entries.push(Entry {
                    offset,
                    len,
                    crc: word(&r[12..]),
                });
                offset += len as u64;
            }
        }
        let file = aps4::file(&path.with_extension("aps4"), layer, version)
            .ok()
            .filter(|(_, crc)| *crc == check)
            .map(|(f, _)| f);
        Ok((
            areas,
            Self {
                orbital,
                file,
                entries,
                version,
                check,
                cache: Cache::shared(opt),
                net: Network::default(),
            },
        ))
    }

    fn read(&self, job: &Job, id: usize) -> io::Result<Page> {
        let e = &self.entries[id];
        let decode = |bytes: &[u8]| aps4::decompress(bytes, PAGE_BYTES);
        if let Some(f) = &self.file
            && let Ok(data) = aps4::checked(f, e.offset, e.len, e.crc)
        {
            return Ok(Page {
                pixels: decode(&data)?,
                pin: None,
                source: "installed",
            });
        }
        // Optional orbital data never falls through to the ortho mirror or cache.
        if self.orbital {
            return Err(io::ErrorKind::NotFound.into());
        }
        let name = format!(
            "aps4-earth-ortho-{}-{:08x}-{id}-{:08x}.block",
            self.version, self.check, e.crc
        );
        let valid = |data: &[u8]| crc32fast::hash(data) == e.crc;
        if let Some((data, pin)) = self.cache.read(&name, e.len, valid) {
            return Ok(Page {
                pixels: decode(&data)?,
                pin: Some(pin),
                source: "cache",
            });
        }
        let base = earth::options()
            .remote
            .as_ref()
            .ok_or(io::ErrorKind::NotFound)?;
        let url = format!(
            "{}/{}/imagery.aps4",
            base.trim_end_matches('/'),
            self.version
        );
        self.net.verify(&url, b"ORTH", self.version, self.check)?;
        job.active()?;
        let bytes = self.net.range(&url, e.offset, e.len)?;
        if !valid(&bytes) {
            return Err(invalid());
        }
        let pixels = decode(&bytes)?;
        job.active()?;
        Ok(Page {
            pixels,
            pin: self.cache.write(name, &bytes).ok(),
            source: "mirror",
        })
    }
}

pub struct Page {
    pub pixels: Vec<u8>,
    pub pin: Option<Arc<()>>,
    pub source: &'static str,
}
pub struct Job {
    pub id: usize,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
}
impl Job {
    fn active(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    }
}

pub struct Provider {
    pub areas: Vec<Area>,
    pub jobs: mpsc::SyncSender<Job>,
    pub replies: mpsc::Receiver<(Job, io::Result<Page>)>,
}

impl Provider {
    pub fn open(version: u32) -> io::Result<Self> {
        let mut areas = Vec::new();
        let mut packs = Vec::new();
        for orbital in [true, false] {
            if orbital && !earth::options().orbit {
                continue;
            }
            match Pack::open(version, orbital) {
                Ok((rows, pack)) => {
                    packs.push((areas.len() * PAGES, pack));
                    areas.extend(rows);
                }
                Err(e) if orbital && e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => eprintln!(
                    "{} directory: {e}",
                    if orbital { "orbit" } else { "imagery" }
                ),
            }
        }
        if packs.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let packs = Arc::new(packs);
        let (jobs, rx) = mpsc::sync_channel::<Job>(12);
        let rx = Arc::new(Mutex::new(rx));
        let (tx, replies) = mpsc::sync_channel(12);
        for _ in 0..2 {
            let (rx, tx, source) = (rx.clone(), tx.clone(), packs.clone());
            std::thread::Builder::new()
                .name("imagery".into())
                .spawn(move || {
                    loop {
                        let Ok(job) = rx.lock().unwrap().recv() else {
                            break;
                        };
                        if job.active().is_err() {
                            continue;
                        }
                        let (offset, pack) = source
                            .iter()
                            .rev()
                            .find(|(offset, _)| *offset <= job.id)
                            .unwrap();
                        let result = pack.read(&job, job.id - offset);
                        if job.active().is_ok() && tx.send((job, result)).is_err() {
                            break;
                        }
                    }
                })?;
        }
        Ok(Self {
            areas,
            jobs,
            replies,
        })
    }
}

#[cfg(all(test, feature = "earth-data"))]
mod tests {
    use super::*;
    #[test]
    fn installed_pages_have_identical_borders_at_every_mip() {
        for orbital in [false, true] {
            let (areas, pack) = Pack::open(crate::bodies::EARTH.layer.version, orbital).unwrap();
            assert!(!areas.is_empty());
            let read = |id| {
                pack.read(
                    &Job {
                        id,
                        generation: 1,
                        cancel: Arc::default(),
                    },
                    id,
                )
                .unwrap()
                .pixels
            };
            for area in 0..areas.len() {
                let first = area * PAGES;
                let pages: Vec<_> = (first..first + PAGES).map(read).collect();
                for (level, offset) in [0, 1, 5, 21].into_iter().enumerate() {
                    let n = 1 << level;
                    for j in 0..n {
                        for i in 0..n {
                            let k = offset + j * n + i;
                            let mut start = 0;
                            for w in WIDTHS {
                                let w = w as usize;
                                let overlap = w / 9;
                                let row = w * 4;
                                if i + 1 < n {
                                    for y in 0..w {
                                        let x = start + y * row;
                                        assert_eq!(
                                            pages[k][x + row - overlap * 4..x + row],
                                            pages[k + 1][x..x + overlap * 4]
                                        );
                                    }
                                }
                                if j + 1 < n {
                                    let end = start + w * row;
                                    assert_eq!(
                                        pages[k][end - overlap * row..end],
                                        pages[k + n][start..start + overlap * row]
                                    );
                                }
                                start += w * row;
                            }
                            assert_eq!(start, PAGE_BYTES);
                        }
                    }
                }
            }
        }
    }
}
