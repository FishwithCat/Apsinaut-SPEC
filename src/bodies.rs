//! Application catalog and survey coordinates. All angles are east-positive radians.
use crate::{atmosphere::Atmosphere, geo::*, planet::*};
use bevy_math::DVec3;
use std::path::{Path, PathBuf};

pub const R: f64 = 6_371_000.;

pub const WGS84: Ellipsoid = Ellipsoid {
    a: 6_378_137.,
    b: 6_378_137. * (1. - 1. / 298.257223563),
};
pub const SPHERE: Ellipsoid = Ellipsoid { a: R, b: R };

pub const ORIGIN: Site = Site {
    lat: 19.403315589686887_f64.to_radians(),
    lon: (-155.29243806030556_f64).to_radians(),
    h: 0.,
};
pub fn detail_path() -> PathBuf {
    let local = std::env::current_exe()
        .unwrap()
        .with_file_name("assets/detail.tiles");
    let macos = local.parent().unwrap().parent().unwrap();
    if macos.ends_with("Contents/MacOS") {
        macos
            .parent()
            .unwrap()
            .join("Resources/assets/detail.tiles")
    } else if local.exists() || local.with_file_name("earth.aps4").exists() {
        local
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/detail.tiles")
    }
}

impl Site {
    pub fn summit(h: f64) -> Self {
        Self {
            lat: 19.42_f64.to_radians(),
            lon: (-155.28_f64).to_radians(),
            h,
        }
    }
}
impl Pose {
    pub fn new(h: f64, pitch_deg: f64) -> Self {
        let site = Site::summit(h);
        let [east, north, up] = site.enu();
        Self {
            site,
            photo: Photo::default(),
            yaw: 0.,
            pitch: pitch_deg.to_radians(),
            sun: (north + 0.23 * east + 0.085 * up).normalize(),
        }
    }
}

impl Star {
    pub fn direction(self, seconds: f64) -> DVec3 {
        if let Star::Fixed(sun) = self {
            return sun;
        }
        // USNO approximate geocentric solar coordinates, mean equator
        // and equinox of date. See docs/M2.3.md for time assumptions.
        let d = seconds / crate::clock::DAY;
        let g = (357.529 + 0.98560028 * d).to_radians();
        let l = (280.459 + 0.98564736 * d + 1.915 * g.sin() + 0.020 * (2. * g).sin()).to_radians();
        let (se, ce) = (23.439 - 0.00000036 * d).to_radians().sin_cos();
        let (sl, cl) = l.sin_cos();
        DVec3::new(cl, ce * sl, se * sl)
    }
}

pub const EARTH: BodyDefinition = BodyDefinition {
    spin: Spin {
        phase: (18.697375_f64 * 15.).to_radians(),
        period: 86400. * 24. / 24.065709824279,
        ..Spin::STILL
    },
    star: Star::Solar,
    layer: ElevationLayer {
        body: BodyId::new("earth"),
        dataset: Dataset::Survey,
        version: 2026121801,
    },
    shape: WGS84,
    material: Material::Mapped { origin: ORIGIN },
    environment: Environment {
        atmosphere: Some(Atmosphere::standard(6371., 100.)),
        clouds_km: Some([2., 4.]),
        water_m: Some(0.),
    },
    min_height: -650.,
};
pub const CHECK: BodyDefinition = BodyDefinition {
    spin: Spin::STILL,
    star: Star::Fixed(DVec3::X),
    layer: ElevationLayer {
        body: BodyId::new("sphere"),
        dataset: Dataset::Analytic,
        version: 1,
    },
    shape: SPHERE,
    material: Material::Calibration,
    environment: Environment {
        clouds_km: None,
        water_m: None,
        ..EARTH.environment
    },
    min_height: 0.,
};
pub const DRY: BodyDefinition = BodyDefinition {
    spin: Spin {
        period: -43200.,
        phase: 120_f64.to_radians(),
        pole: DVec3::new(0., 0.6, 0.8),
        ..Spin::STILL
    },
    star: Star::Fixed(DVec3::X),
    layer: ElevationLayer {
        body: BodyId::new("dry-test"),
        dataset: Dataset::Relief { seed: 81723 },
        version: 1,
    },
    shape: Ellipsoid {
        a: 1_000_000.,
        b: 1_000_000.,
    },
    material: Material::Regolith,
    environment: Environment {
        atmosphere: None,
        clouds_km: None,
        water_m: None,
    },
    min_height: -4000.,
};

#[derive(Clone)]
pub struct Catalog(Vec<BodyDefinition>);
impl Default for Catalog {
    fn default() -> Self {
        Self(vec![
            #[cfg(feature = "earth-data")]
            EARTH,
            DRY,
        ])
    }
}
impl Catalog {
    pub fn default_body(&self) -> BodyDefinition {
        self.0[0]
    }
    pub fn get(&self, name: &str) -> Result<BodyDefinition, String> {
        self.0
            .iter()
            .find(|b| b.name() == name)
            .copied()
            .ok_or_else(|| format!("unknown body {name}"))
    }
    pub fn next(&self, current: BodyDefinition) -> BodyDefinition {
        let i = self.0.iter().position(|b| *b == current);
        self.0[i.map_or(0, |i| (i + 1) % self.0.len())]
    }
    // id,radius_m,seed,version,atmosphere_top_m. Replacing the built-in
    // procedural configuration is allowed, duplicate file entries are not.
    pub fn extend(&mut self, text: &str) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let invalid = || format!("invalid body on line {}", i + 1);
            let fields: Vec<_> = line.split(',').map(str::trim).collect();
            let [id, radius, seed, version, top, extra @ ..] = fields.as_slice() else {
                return Err(invalid());
            };
            let a = radius.parse::<f64>().map_err(|_| invalid())?;
            let seed = seed.parse().map_err(|_| invalid())?;
            let version = version.parse().map_err(|_| invalid())?;
            let top = top.parse::<f64>().map_err(|_| invalid())?;
            if id.is_empty()
                || id.len() > 32
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || *id == EARTH.name()
                || *id == CHECK.name()
                || !seen.insert(*id)
                || !(100_000.0..=10_000_000.).contains(&a)
                || version == 0
                || !(0.0..=a).contains(&top)
            {
                return Err(invalid());
            }
            let mut body = DRY;
            if !extra.is_empty() {
                let values = extra
                    .iter()
                    .map(|v| v.parse::<f64>())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| invalid())?;
                let &[epoch, x, y, z, phase, period] = values.as_slice() else {
                    return Err(invalid());
                };
                if !values.iter().all(|v| v.is_finite())
                    || epoch.abs() > 1e10
                    || phase.abs() > std::f64::consts::TAU
                    || (period != 0. && period.abs() < 1.)
                {
                    return Err(invalid());
                }
                let pole = DVec3::new(x, y, z).try_normalize().ok_or_else(invalid)?;
                body.spin = Spin {
                    epoch,
                    pole,
                    phase,
                    period,
                };
            }
            body.layer = ElevationLayer {
                body: BodyId::new(id),
                dataset: Dataset::Relief { seed },
                version,
            };
            body.shape = Ellipsoid { a, b: a };
            body.environment.atmosphere =
                (top > 0.).then(|| Atmosphere::standard(a / 1000., top / 1000.));
            if let Some(old) = self.0.iter_mut().find(|b| b.name() == *id) {
                *old = body;
            } else {
                self.0.push(body)
            }
        }
        Ok(())
    }
}

impl BodyDefinition {
    // Disjoint stone and tuft probabilities, followed by woody cover.
    pub fn scatter_weights(self, p: Site) -> (f64, f64, f64) {
        match self.material {
            Material::Mapped { .. } => {
                let cover = crate::earth::landcover().at(p);
                let warm = (1. - p.lat.abs() / 0.8).clamp(0., 1.);
                (
                    0.04 * cover.x + 0.02 * cover.y + cover.z * (0.78 - 0.65 * warm),
                    0.76 * cover.x + 0.51 * cover.y,
                    cover.y,
                )
            }
            Material::Regolith => (0.44, 0., 0.),
            Material::Calibration => (0., 0., 0.),
        }
    }

    pub fn hydrography(self) -> Option<&'static crate::water::Mask> {
        match self.layer.dataset {
            Dataset::Survey if self.environment.water_m.is_some() => {
                Some(crate::earth::hydrography())
            }
            _ => None,
        }
    }

    pub fn source(self, path: Option<&Path>) -> std::sync::Arc<dyn crate::tiles::TileSource> {
        match self.layer.dataset {
            Dataset::Survey => {
                let options = crate::earth::options();
                if !options.legacy
                    && path.is_none_or(|p| p == options.region_dir().join("detail.tiles"))
                {
                    match crate::aps4::Aps4::open(
                        self.shape,
                        self.layer.version,
                        path.is_some(),
                        options,
                    ) {
                        Ok(pack) => return std::sync::Arc::new(pack),
                        Err(e) => eprintln!("APS4 root: {e}, using APS3"),
                    }
                }
                std::sync::Arc::new(crate::aps3::Aps3::open(
                    crate::earth::BASE,
                    self.shape,
                    path,
                ))
            }
            Dataset::Relief { seed } => {
                std::sync::Arc::new(crate::relief::Relief::new(self.shape, seed))
            }
            Dataset::Analytic => std::sync::Arc::new(crate::relief::Flat(self.shape)),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_keeps_shape_and_identity_independent() {
        let mut catalog = Catalog::default();
        catalog
            .extend("twin,1000000,123,3,0\nsmall,540000,13,4,35000")
            .unwrap();
        let twin = catalog.get("twin").unwrap();
        let small = catalog.get("small").unwrap();
        assert_eq!(twin.shape, DRY.shape);
        assert_ne!(twin.layer, DRY.layer);
        assert_eq!(small.shape.a, 540000.);
        let atm = small.environment.atmosphere.unwrap();
        assert_eq!((atm.radius, atm.top), (540., 35.));
        for invalid in [
            "bad,0,12,1,0",
            "bad,NaN,0,1,0",
            "bad,1000000,12,0,0",
            "bad,1000000,12,1,-1",
            "earth,1000000,12,1,0",
            "unknown unit,1km,12,1,1",
        ] {
            assert!(catalog.extend(invalid).is_err());
        }
    }
}

#[test]
fn catalog_spin_extension() {
    let mut catalog = Catalog::default();
    catalog
        .extend("retro,500000,12,1,0,123,0,2,0,1.25,-4000\nstill,500000,12,1,0,0,0,0,1,0,0")
        .unwrap();
    let spin = catalog.get("retro").unwrap().spin;
    assert_eq!(spin.pole, DVec3::Y);
    assert_eq!(spin.angle(123.), 1.25);
    assert_eq!(spin.period, -4000.);
    assert_eq!(catalog.get("still").unwrap().spin, Spin::STILL);
    for extra in ["1", "0,0,0,0,0,0", "NaN,0,0,1,0,0", "0,0,0,1,0,inf"] {
        assert!(
            catalog
                .extend(&format!("bad,500000,12,1,0,{extra}"))
                .is_err()
        );
    }
}
