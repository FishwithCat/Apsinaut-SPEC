//! Earth bundle. An asset-free build registers only procedural bodies.
macro_rules! asset {
    ($path:literal) => {{
        #[cfg(feature = "earth-data")]
        {
            include_bytes!(concat!("../assets/", $path))
        }
        #[cfg(not(feature = "earth-data"))]
        {
            &[]
        }
    }};
}
pub const BASE: &[u8] = asset!("base.tiles");
#[cfg(feature = "earth-data")]
pub const CHECKPOINTS: &str = include_str!("../assets/checkpoints.csv");
#[cfg(not(feature = "earth-data"))]
pub const CHECKPOINTS: &str = "";
pub const WORLD: &[u8] = asset!("world.png");
pub const GRAIN: &[u8] = asset!("grain.png");
pub const WAVES: &[u8] = asset!("waves.png");
pub const BANKS: &[u8] = asset!("banks.png");
pub const TRADES: &[u8] = asset!("trades.png");
pub const FRONTS: &[u8] = asset!("fronts.png");
pub const COVERAGE: &[u8] = asset!("coverage.png");
pub const BILLOWS: &[u8] = asset!("billows.r8");

#[derive(Clone)]
pub struct Options {
    pub lod: crate::surface::Lod,
    pub air_mode: crate::atmosphere::Mode,
    pub cloud_mode: crate::render::CloudMode,
    pub assets: std::path::PathBuf,
    pub cache: std::path::PathBuf,
    pub limit: u64,
    pub remote: Option<String>,
    pub stats: bool,
    pub interactive: bool,
    pub warm_start: bool,
    pub legacy: bool,
    pub regional: bool,
    pub imagery: bool,
    pub orbit: bool,
    pub lights: bool,
    pub clouds: bool,
    pub water: bool,
    pub fixed_weather: bool,
    pub legacy_weather: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            lod: Default::default(),
            air_mode: Default::default(),
            cloud_mode: Default::default(),
            assets: crate::bodies::detail_path().parent().unwrap().into(),
            cache: std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("Library/Caches/Apsinaut"),
            limit: 5 << 30,
            remote: None,
            stats: false,
            interactive: false,
            warm_start: false,
            legacy: false,
            regional: true,
            imagery: true,
            orbit: true,
            lights: true,
            clouds: true,
            water: true,
            fixed_weather: false,
            legacy_weather: false,
        }
    }
}
pub static OPTIONS: std::sync::OnceLock<Options> = std::sync::OnceLock::new();
pub fn options() -> &'static Options {
    OPTIONS.get_or_init(Options::default)
}

pub fn hydrography() -> &'static crate::water::Mask {
    static MASK: std::sync::OnceLock<crate::water::Mask> = std::sync::OnceLock::new();
    MASK.get_or_init(|| crate::water::Mask::decode(asset!("water.bin")))
}

pub fn landcover() -> &'static crate::landcover::LandCover {
    static DATA: std::sync::OnceLock<crate::landcover::LandCover> = std::sync::OnceLock::new();
    DATA.get_or_init(|| crate::landcover::LandCover::decode(asset!("landcover.bin")))
}

impl Options {
    // Installed bundles keep all optional files together. Retain the flat
    // source tree and older unpacked releases as valid inputs.
    pub fn region_dir(&self) -> std::path::PathBuf {
        let pack = self.assets.join("packs/hawaii");
        if pack.is_dir() {
            pack
        } else {
            self.assets.clone()
        }
    }
    pub fn layer_path(&self, name: &str) -> std::path::PathBuf {
        if name == "detail.aps4" {
            self.region_dir().join(name)
        } else {
            self.assets.join(name)
        }
    }
    pub fn regional_maps(&self) -> Option<[Vec<u8>; 4]> {
        if !self.regional {
            return None;
        }
        let dir = self.region_dir();
        let read = |name: &str, len, crc| {
            let path = dir.join(name);
            if path.metadata().ok()?.len() != len {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            (crc32fast::hash(&bytes) == crc).then_some(bytes)
        };
        Some([
            read("hawaii.png", 219139, 0x1795fcbb)?,
            read("basalt.png", 2730393, 0x6287739a)?,
            read("coast.png", 205846, 0x0412c9cd)?,
            read("slopes.png", 9678821, 0x386ab077)?,
        ])
    }
}

// Historic APS4 parents contain downsampled survey values. Restore global
// samples at *every* shared level, including duplicate edge vertices.
use crate::tiles::{Key, POINTS};
pub type BaseGrid = std::collections::HashMap<Key, Vec<i32>>;
pub fn base_grid(version: u32) -> &'static BaseGrid {
    static BASE_GRID: std::sync::OnceLock<BaseGrid> = std::sync::OnceLock::new();
    let bytes: &[u8] = asset!("base_surface.bin");
    assert_eq!(crate::aps4::word(bytes), version);
    BASE_GRID.get_or_init(|| {
        let data = crate::aps4::decompress(&bytes[12..], crate::aps4::word(&bytes[4..]) as usize)
            .expect("installed base grids");
        assert_eq!(crc32fast::hash(&data), crate::aps4::word(&bytes[8..]));
        data.as_chunks::<{ 6 + POINTS * 4 }>()
            .0
            .iter()
            .map(|row| {
                let key = Key {
                    face: row[0],
                    level: row[1],
                    x: u16::from_le_bytes([row[2], row[3]]) as u32,
                    y: u16::from_le_bytes([row[4], row[5]]) as u32,
                };
                (
                    key,
                    row[6..]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|v| crate::aps4::word(v) as i32)
                        .collect(),
                )
            })
            .collect()
    })
}

// Diagnostic datum only. The APS4 ocean plane remains ellipsoid zero.
pub fn undulation(p: crate::geo::Site) -> f64 {
    let data: &[u8] = asset!("geoid.bin");
    let lon = (p.lon.to_degrees() + 180.).rem_euclid(360.) - 180.;
    let lat = p.lat.to_degrees();
    let mut grid = (0, 720, (lon + 180.) * 2., (90. - lat) * 2.);
    for (i, (west, north)) in [(86., 29.), (-156., 21.)].into_iter().enumerate() {
        let (x, y) = ((lon - west) * 24., (north - lat) * 24.);
        if (0. ..48.).contains(&x) && (0. ..48.).contains(&y) {
            grid = (720 * 361 + i * 49 * 49, 49, x, y);
        }
    }
    let (start, w, x, y) = grid;
    let row = |j: usize| {
        let at = |i: usize| {
            let k = 2 * (start + j * w + i % w);
            f64::from(i16::from_le_bytes([data[k], data[k + 1]])) * 0.01
        };
        at(x as usize) * (1. - x.fract()) + at(x as usize + 1) * x.fract()
    };
    row(y as usize) * (1. - y.fract()) + row((y as usize + 1).min(360)) * y.fract()
}

pub fn night(path: &std::path::Path, version: u32) -> std::io::Result<Vec<u8>> {
    use crate::aps4;
    let (file, crc) = aps4::file(path, b"NITE", version)?;
    let len = file
        .metadata()?
        .len()
        .checked_sub(16)
        .ok_or_else(aps4::invalid)?;
    if !(1..=16 << 20).contains(&len) {
        return Err(aps4::invalid());
    }
    let data = aps4::checked(&file, 16, len as usize, crc)?;
    let size = (0..13).map(|l| (8192 >> l) * (4096 >> l)).sum();
    aps4::decompress(&data, size)
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn night_rejects_mismatched_layers_and_damaged_payloads() {
    use std::fs;
    let version = crate::bodies::EARTH.layer.version;
    let dir = options().assets.join("packs/orbit");
    assert!(night(&dir.join("orbit.aps4"), version).is_err());
    let source = dir.join("night.aps4");
    assert!(night(&source, version + 1).is_err());
    let data = night(&source, version).unwrap();
    assert!(data.contains(&0) && data.contains(&250));
    let path = std::env::temp_dir().join(format!("night-{}.aps4", std::process::id()));
    let mut bytes = fs::read(source).unwrap();
    bytes[19] ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(night(&path, version).is_err());
    fs::remove_file(path).unwrap();
}
