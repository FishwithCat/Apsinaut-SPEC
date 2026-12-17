//! Procedural elevation evaluated on unit normals, independent of face and LOD.
use crate::{geo::Ellipsoid, tiles::*};
use bevy_math::DVec3;
use std::io;

pub struct Relief {
    shape: Ellipsoid,
    phase: f64,
}

impl Relief {
    pub fn new(shape: Ellipsoid, seed: u32) -> Self {
        Self {
            shape,
            phase: f64::from(seed.wrapping_mul(2654435761)) * (std::f64::consts::TAU / 4294967296.),
        }
    }

    pub fn height(&self, up: DVec3) -> f64 {
        // Chord distance from +X. A raised rim surrounds a 1,450 m deep
        // basin, with an isolated peak to the east. The seeded ridge field
        // fades to zero at the centre so the floor is known analytically.
        let d = up.distance(DVec3::X);
        let r = d / 0.008;
        let peak = up.distance(DVec3::new(1., 0.018, 0.005).normalize()) / 0.004;
        let u = up.y + 0.34 * up.z + 0.62 * up.x;
        let v = up.z - 0.37 * up.y;
        let ridge = |k: f64| {
            ((k * u + (k * 0.51 * v).sin() + self.phase).sin() * (k * v - self.phase).cos()).abs()
        };
        let relief = 1250. * ridge(29.)
            + 460. * ridge(121.)
            + 95. * ridge(601.)
            + 17. * ridge(3100.)
            + 2.2 * ridge(20000.);
        // Erode the rim with several frequencies of fluting. Fade all
        // azimuthal terms at the origin and outside the ejecta blanket.
        let local = if r < 2. {
            let az = up.z.atan2(up.y);
            let flutes = (9. * az + 2. * r + self.phase).sin() * 0.49
                + (21. * az - 3. * r).sin() * 0.27
                + (37. * az + 4. * r).cos() * 0.16
                + (79. * az + r).sin() * 0.08;
            let fade = r.min(1.).powi(2) * (2. - r).min(1.).powi(2);
            let rim = (-22. * (r - 1. - 0.09 * flutes).powi(2)).exp();
            fade * (rim * (870. + 570. * flutes) + 330. * flutes)
        } else {
            0.
        };
        let apron = (r * 3.).min(1.).powi(2);
        -1450. * (-2. * r * r).exp()
            + local
            + 3200. * (-peak * peak).exp()
            + apron * (relief - 750.)
    }
}
impl TileSource for Relief {
    fn summary(&self, key: Key) -> Option<Summary> {
        if key.face >= 6 || key.level > 17 {
            return None;
        }
        let scale = 1. / (1u32 << key.level) as f64;
        let center = key.direction(N / 2, N / 2).normalize();
        let h = self.height(center);
        let spread = scale * 3_500_000.;
        let cell = 2. * scale / N as f64;
        let local = center.distance(DVec3::X) < 0.04 + scale * 1.5;
        let curvature = if local { 1.2e9 } else { 2.5e8 };
        Some(Summary {
            low: (h - spread).max(-2200.),
            high: (h + spread).min(4900.),
            error: (curvature * cell * cell).min(260_000. * cell).min(4100.),
            branch: key.level < 17,
        })
    }
    fn read(&self, key: Key) -> io::Result<Tile> {
        if self.summary(key).is_none() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(generate(self.shape, key, |up| self.height(up)))
    }
}

fn generate(shape: Ellipsoid, key: Key, height: impl Fn(DVec3) -> f64) -> Tile {
    let points = (0..POINTS)
        .map(|i| {
            let d = key.direction(i % SIDE, i / SIDE);
            position(shape, d, height(d.normalize()))
        })
        .collect();
    Tile::build(points, key, key.level == 17)
}

pub struct Flat(pub Ellipsoid);
impl TileSource for Flat {
    fn summary(&self, key: Key) -> Option<Summary> {
        (key.level == 0 && key.face < 6).then_some(Summary {
            low: 0.,
            high: 0.,
            error: 0.,
            branch: false,
        })
    }
    fn read(&self, key: Key) -> io::Result<Tile> {
        Ok(generate(self.0, key, |_| 0.))
    }
}
