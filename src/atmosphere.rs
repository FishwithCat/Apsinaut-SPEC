// Optical transmission from a point in the atmosphere to the sun. Sample
// height quadratically to resolve the dense lower layers. The table assumes
// a local mean radius; the camera ray itself uses the reference ellipsoid quadratic.
use bevy_math::DVec3;

pub const WIDTH: u32 = 384;
pub const HEIGHT: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
    pub radius: f64,
    pub top: f64,
    rayleigh: DVec3,
    mie: f64,
    ozone: DVec3,
}
impl Atmosphere {
    /// Daylight tables treat the sun's zenith angle as constant along
    /// the chord. Fade back to per-sample sunlight before twilight or
    /// when the visible surface spans a large range of solar elevations.
    pub fn daylight_weight(self, height_km: f64, cosine: f64) -> f64 {
        let fade = |x: f64| {
            let u = x.clamp(0., 1.);
            u * u * (3. - 2. * u)
        };
        fade((cosine - 0.35) / 0.2) * fade((0.14 - height_km / self.radius) / 0.06)
    }

    pub const fn standard(radius: f64, top: f64) -> Self {
        Self {
            radius,
            top,
            rayleigh: DVec3::new(0.0058, 0.0135, 0.0331),
            mie: 0.0044,
            ozone: DVec3::new(0.00065, 0.00188, 0.000085),
        }
    }
    pub fn shader(self) -> String {
        let Self {
            radius,
            top,
            rayleigh: r,
            mie,
            ozone: o,
        } = self;
        format!(
            "const MEAN: f32 = {radius:?}; const TOP: f32 = {top:?};
            const RAYLEIGH = vec3f({:?},{:?},{:?}); const MIE: f32 = {mie:?};
            const OZONE = vec3f({:?},{:?},{:?});\n{}",
            r.x,
            r.y,
            r.z,
            o.x,
            o.y,
            o.z,
            include_str!("sunlight.wgsl")
        )
    }
    fn transmission(self, h: f64, mu: f64) -> DVec3 {
        let r = self.radius + h;
        let b = r * mu;
        if b < 0. && b * b > h * (r + self.radius) {
            return DVec3::ZERO;
        }
        let length = (b * b + (self.top - h) * ((self.radius + self.top) + r)).sqrt() - b;
        let mut depth = DVec3::ZERO;
        for i in 0..96 {
            let t = (i as f64 + 0.5) * length / 96.;
            let alt = (r * r + t * (t + 2. * b)).sqrt() - self.radius;
            let ozone = (1. - (alt - 25.).abs() / 15.).max(0.);
            depth += self.rayleigh * (-alt / 8.).exp()
                + DVec3::splat(self.mie * (-alt / 1.2).exp())
                + self.ozone * ozone;
        }
        (-depth * length / 96.).exp()
    }

    pub fn sunlight(self) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
        for y in 0..HEIGHT {
            let h = self.top * (y as f64 / (HEIGHT - 1) as f64).powi(2);
            // Every row begins at its own horizon. Never interpolate across
            // the shadow boundary, where transmission is discontinuous.
            let horizon = -(h * ((2. * self.radius) + h)).sqrt() / (self.radius + h);
            for x in 0..WIDTH {
                let u = x as f64 / (WIDTH - 1) as f64;
                let mu = (horizon + (1. - horizon) * u * u).max(horizon + 1e-10);
                let rgb = self.transmission(h, mu);
                pixels.extend(rgb.to_array().map(|v| (255. * v).round() as u8));
                pixels.push(255);
            }
        }
        pixels
    }
}
// Keep at most one CPU table per renderer. The key includes geometry and
// scattering coefficients. A vacuum never creates a GPU lookup texture.
#[derive(Default)]
pub struct Lookup(Option<(Atmosphere, Vec<u8>)>);
impl Lookup {
    pub fn get(&mut self, params: Atmosphere) -> &[u8] {
        if self.0.as_ref().is_none_or(|(key, _)| *key != params) {
            self.0 = Some((params, params.sunlight()));
        }
        &self.0.as_ref().unwrap().1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn daylight_domain_and_ellipsoid_chords() {
        let air = Atmosphere::standard(6371., 100.);
        assert_eq!(air.daylight_weight(0., 0.35), 0.);
        assert_eq!(air.daylight_weight(1000., 1.), 0.);
        assert_eq!(air.daylight_weight(400., 0.55), 1.);
        assert!((air.daylight_weight(0.11 * air.radius, 0.45) - 0.25).abs() < 1e-12);
        // The interpolation in transport.wgsl must follow the same family
        // of scaled ellipsoids as the ray/terrain and cloud intersections.
        let metric = DVec3::new(1., 1., (6378.137_f64 / 6356.752).powi(2));
        let q = |v: DVec3| v.dot(metric * v);
        let eye = DVec3::new(0.36, -0.48, 0.8);
        for ray in [DVec3::X, DVec3::Z, -eye, DVec3::new(0.8, 0.6, 0.)] {
            for t in [0., 0.0001, 0.002, 0.1, 0.3] {
                let chord = t * ray;
                for u in [0., 0.2, 0.5, 0.88, 1.] {
                    let expected = q(eye + u * chord);
                    let table = (1. - u) * q(eye) + u * q(eye + chord) - u * (1. - u) * q(chord);
                    assert!((expected - table).abs() < 1e-12);
                }
            }
        }
    }

    #[test]
    fn orbital_chords_exclude_vacuum() {
        let top = 1. + 100. / 6378.;
        let eye = DVec3::Z * (1. + 400. / 6378.);
        let q0 = top * top - 1.;
        for slope in [0., 0.35, 0.8, 1.5] {
            let ray = DVec3::new(slope, 0., -1.).normalize();
            let b = -eye.dot(ray);
            let d = b * b - (eye.length_squared() - 1.);
            let entry = b - (d + q0).sqrt();
            let surface = b - d.sqrt();
            assert!(0. < entry && entry < surface);
            for u in [0., 0.5, 1.] {
                let actual = (eye + ray * (entry + u * (surface - entry))).length_squared();
                let table = (1. - u) * q0 - u * (1. - u) * (surface - entry).powi(2);
                assert!((actual - 1. - table).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn eclipse_and_extinction() {
        let transmission = |h, mu| Atmosphere::standard(6371., 100.).transmission(h, mu);
        assert_eq!(transmission(0., -0.1), DVec3::ZERO);
        assert!(transmission(80., -0.1).x > 0.9);
        assert_eq!(transmission(100., 1.), DVec3::ONE);
        let sunset = transmission(0., 0.);
        assert!(sunset.x > sunset.y && sunset.y > sunset.z);
        assert!(transmission(0., 1.).cmpgt(sunset).all());
    }
}
