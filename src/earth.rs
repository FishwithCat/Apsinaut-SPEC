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
pub const HAWAII: &[u8] = asset!("hawaii.png");
pub const BASALT: &[u8] = asset!("basalt.png");
pub const COAST: &[u8] = asset!("coast.png");
pub const SLOPES: &[u8] = asset!("slopes.png");
pub const WAVES: &[u8] = asset!("waves.png");
pub const WEATHER: &[u8] = asset!("weather.png");
pub const COVERAGE: &[u8] = asset!("coverage.png");
pub const BILLOWS: &[u8] = asset!("billows.r8");

// The optional local enhancement is selected once at launch and only read
// when the mapped material is active. Procedural bodies never open this file.
pub static REGION: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

#[derive(Clone)]
pub struct Options {
    pub assets: std::path::PathBuf,
    pub cache: std::path::PathBuf,
    pub limit: u64,
    pub remote: Option<String>,
    pub stats: bool,
    pub interactive: bool,
    pub warm_start: bool,
    pub legacy: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            assets: crate::bodies::detail_path().parent().unwrap().into(),
            cache: std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("Library/Caches/Apsinaut"),
            limit: 5 << 30,
            remote: None,
            stats: false,
            interactive: false,
            warm_start: false,
            legacy: false,
        }
    }
}
pub static OPTIONS: std::sync::OnceLock<Options> = std::sync::OnceLock::new();
pub fn options() -> &'static Options {
    OPTIONS.get_or_init(Options::default)
}
