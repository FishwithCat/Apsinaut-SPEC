//! Only verified, replaceable network blocks live here. Installed files
//! (including user-kept regional packs) are outside the eviction namespace.
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

struct Entry {
    size: u64,
    used: SystemTime,
    pin: Weak<()>,
}
#[derive(Default)]
struct Index {
    entries: HashMap<String, Entry>,
    size: u64,
}
pub struct Cache {
    dir: PathBuf,
    limit: u64,
    index: OnceLock<Mutex<Index>>,
}
impl Cache {
    // Terrain and imagery must evict against the same quota and pin set.
    pub fn shared(options: &crate::earth::Options) -> Arc<Self> {
        static STORES: OnceLock<Mutex<Vec<Weak<Cache>>>> = OnceLock::new();
        let mut stores = STORES.get_or_init(Default::default).lock().unwrap();
        stores.retain(|s| s.strong_count() > 0);
        let dir = options.cache.join("aps4");
        if let Some(cache) = stores
            .iter()
            .filter_map(Weak::upgrade)
            .find(|s| s.dir == dir && s.limit == options.limit)
        {
            return cache;
        }
        let cache = Arc::new(Self::new(dir, options.limit));
        stores.push(Arc::downgrade(&cache));
        cache
    }

    pub fn new(dir: PathBuf, limit: u64) -> Self {
        Self {
            dir,
            limit,
            index: OnceLock::new(),
        }
    }
    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index
            .get_or_init(|| {
                let mut idx = Index::default();
                if let Ok(files) = fs::read_dir(&self.dir) {
                    for file in files.flatten() {
                        let name = file.file_name().to_string_lossy().into_owned();
                        if name.starts_with("aps4-")
                            && name.ends_with(".block")
                            && let Ok(m) = file.metadata()
                            && m.is_file()
                        {
                            idx.size += m.len();
                            idx.entries.insert(
                                name,
                                Entry {
                                    size: m.len(),
                                    used: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                                    pin: Weak::new(),
                                },
                            );
                        }
                    }
                }
                self.make_room(&mut idx, 0);
                Mutex::new(idx)
            })
            .lock()
            .unwrap()
    }
    fn make_room(&self, idx: &mut Index, bytes: u64) -> bool {
        while idx.size.saturating_add(bytes) > self.limit {
            let Some((name, _)) = idx
                .entries
                .iter()
                .filter(|(_, e)| e.pin.strong_count() == 0)
                .min_by_key(|(_, e)| e.used)
            else {
                return false;
            };
            let name = name.clone();
            if let Err(e) = fs::remove_file(self.dir.join(&name))
                && e.kind() != io::ErrorKind::NotFound
            {
                return false;
            }
            idx.size -= idx.entries.remove(&name).unwrap().size;
        }
        true
    }
    pub fn read(
        &self,
        name: &str,
        len: usize,
        check: impl Fn(&[u8]) -> bool,
    ) -> Option<(Vec<u8>, Arc<()>)> {
        if self.limit == 0 {
            return None;
        }
        let mut idx = self.index();
        let entry = idx.entries.get_mut(name)?;
        let path = self.dir.join(name);
        let mut f = File::open(&path).ok()?;
        let mut data = vec![0; len];
        if f.metadata().ok()?.len() != len as u64
            || f.read_exact(&mut data).is_err()
            || !check(&data)
        {
            // Do not let a poisoned cache shadow a repaired remote block.
            idx.size -= idx.entries.remove(name)?.size;
            let _ = fs::remove_file(path);
            return None;
        }
        entry.used = SystemTime::now();
        let _ = f.set_modified(entry.used);
        let pin = entry.pin.upgrade().unwrap_or_default();
        entry.pin = Arc::downgrade(&pin);
        Some((data, pin))
    }
    pub fn write(&self, name: String, data: &[u8]) -> io::Result<Arc<()>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if self.limit == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let mut idx = self.index();
        let size = data.len() as u64;
        if size > self.limit || !self.make_room(&mut idx, size) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!(
            "{}.{}.part",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = File::create_new(&tmp)?;
        if let Err(e) = file
            .write_all(data)
            .and_then(|_| fs::rename(&tmp, self.dir.join(&name)))
        {
            let _ = fs::remove_file(tmp);
            return Err(e);
        }
        let pin = Arc::new(());
        idx.size += size;
        if let Some(old) = idx.entries.insert(
            name,
            Entry {
                size,
                used: SystemTime::now(),
                pin: Arc::downgrade(&pin),
            },
        ) {
            idx.size -= old.size
        }
        Ok(pin)
    }
}

#[test]
fn lru_respects_pins_restart_corruption_and_full_disk() {
    let dir = std::env::temp_dir().join(format!("aps4-lru-{}", std::process::id()));
    let cache = Cache::new(dir.clone(), 6);
    let name = |n| format!("aps4-{n}.block");
    let pin = cache.write(name(0), b"00").unwrap();
    cache.write(name(1), b"11").unwrap();
    cache.write(name(2), b"22").unwrap();
    cache.read(&name(1), 2, |_| true).unwrap();
    cache.write(name(3), b"33").unwrap();
    assert!(!dir.join(name(2)).exists());
    assert!(dir.join(name(0)).exists());
    assert!(cache.write(name(4), b"12345").is_err());
    drop(pin);
    let reopened = Cache::new(dir.clone(), 6);
    assert!(reopened.read(&name(0), 2, |_| false).is_none());
    assert!(!dir.join(name(0)).exists());
    fs::remove_dir_all(dir).unwrap();
}
