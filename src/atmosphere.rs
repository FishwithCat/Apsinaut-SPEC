// Optical transmission from a point in the atmosphere to the sun. Sample
// height quadratically to resolve the dense lower layers. The table assumes
// a local mean radius; the camera ray itself uses the reference ellipsoid quadratic.
use crate::geo::Ellipsoid;
use bevy_math::DVec3;
use half::f16;

pub const WIDTH: u32 = 384;
const SUN_ROWS: u32 = 128;
const SKY_ROWS: u32 = 32;
const SKY_COLS: u32 = WIDTH / 3;
pub const HEIGHT: u32 = SUN_ROWS + SKY_ROWS;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Mode {
    #[default]
    Default,
    March,
    Single,
    Refresh,
}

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
    pub fn shader(self, mode: Mode) -> String {
        let Self {
            radius,
            top,
            rayleigh: r,
            mie,
            ozone: o,
        } = self;
        format!(
            "const MULTIPLE: bool = {};
            const SUN_ROWS: f32 = {SUN_ROWS}.;
            const SKY_SIZE = vec2f({SKY_COLS}.,{SKY_ROWS}.);
            const MEAN: f32 = {radius:?}; const TOP: f32 = {top:?};
            const RAYLEIGH = vec3f({:?},{:?},{:?}); const MIE: f32 = {mie:?};
            const OZONE = vec3f({:?},{:?},{:?});\n{}",
            mode != Mode::Single,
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

    fn horizon(self, h: f64) -> f64 {
        -(h * (2. * self.radius + h)).sqrt() / (self.radius + h)
    }

    // One texture, disjoint texel-centre domains. No new sampler or binding
    // in the mapped pass. Preserve weak twilight signals down to half precision.
    fn tables(self) -> Vec<u8> {
        let mut rgb = vec![DVec3::ZERO; (WIDTH * HEIGHT) as usize];
        crate::startup::mark("transmission_begin");
        for y in 0..SUN_ROWS {
            let h = self.top * (y as f64 / (SUN_ROWS - 1) as f64).powi(2);
            let horizon = self.horizon(h);
            for x in 0..WIDTH {
                let u = x as f64 / (WIDTH - 1) as f64;
                let mu = (horizon + (1. - horizon) * u * u).max(horizon + 1e-10);
                rgb[(y * WIDTH + x) as usize] = self.transmission(h, mu);
            }
        }
        crate::startup::mark("transmission_ready");
        for y in 0..SKY_ROWS {
            let h = self.top * (y as f64 / (SKY_ROWS - 1) as f64).powi(2);
            for x in 0..SKY_COLS {
                let u = 1.5 * x as f64 / (SKY_COLS - 1) as f64 - 0.5;
                let (multi, sky, single) = self.diffuse(&rgb, h, u * u.abs());
                let i = ((SUN_ROWS + y) * WIDTH + x) as usize;
                rgb[i] = multi;
                rgb[i + SKY_COLS as usize] = sky;
                rgb[i + 2 * SKY_COLS as usize] = single;
            }
        }
        crate::startup::mark("diffuse_ready");
        let mut pixels = Vec::with_capacity(rgb.len() * 8);
        for pixel in rgb {
            for v in pixel.extend(1.).to_array() {
                pixels.extend(f16::from_f64(v).to_le_bytes());
            }
        }
        pixels
    }

    fn sample_sun(self, table: &[DVec3], h: f64, mu: f64) -> DVec3 {
        let horizon = self.horizon(h);
        if mu < horizon {
            return DVec3::ZERO;
        }
        let x = ((mu - horizon) / (1. - horizon)).sqrt() * (WIDTH - 1) as f64;
        let y = (h / self.top).sqrt() * (SUN_ROWS - 1) as f64;
        let i = x.min((WIDTH - 2) as f64) as usize;
        let j = y.min((SUN_ROWS - 2) as f64) as usize;
        let row = |k: usize| {
            let start = k * WIDTH as usize + i;
            table[start].lerp(table[start + 1], x - i as f64)
        };
        row(j).lerp(row(j + 1), y - j as f64)
    }

    // Isotropic closure. Integrate incoming radiance over equal solid
    // angles, then sum higher orders as a geometric series. Separately
    // project the upper hemisphere onto a horizontal diffuse receiver.
    // Energy is relative to solar irradiance, with the 1/(4π) phase
    // applied in the shader. A dark Lambert ground returns 12% of direct.
    fn diffuse(self, table: &[DVec3], h: f64, mu: f64) -> (DVec3, DVec3, DVec3) {
        let r = self.radius + h;
        let mut incident = DVec3::ZERO;
        let mut transfer = DVec3::ZERO;
        let mut sky = DVec3::ZERO;
        let mut sky_transfer = DVec3::ZERO;
        const RINGS: usize = 10;
        const STEPS: usize = 12;
        for ring in 0..RINGS {
            let z = (2. * ring as f64 + 1.) / RINGS as f64 - 1.;
            let b = r * z;
            let ground = z < self.horizon(h);
            let length = if ground {
                -b - (b * b - h * (r + self.radius)).sqrt()
            } else {
                -b + (b * b + (self.top - h) * (self.radius + self.top + r)).sqrt()
            };
            let mut trans = DVec3::ONE;
            let mut gain = DVec3::ZERO;
            let mut direct = DVec3::ZERO;
            // Symmetric azimuth pair with the correct second moment.
            let dx = (0.5 * (1. - z * z) * (1. - mu * mu)).sqrt();
            let sun = |t: f64, alt: f64| {
                let sample = |x| {
                    self.sample_sun(
                        table,
                        alt,
                        (r * mu + t * (z * mu + x)) / (self.radius + alt),
                    )
                };
                0.5 * (sample(dx) + sample(-dx))
            };
            for step in 0..STEPS {
                let edge = |i: usize| {
                    let u = i as f64 / STEPS as f64;
                    length * if ground { u * (2. - u) } else { u * u }
                };
                let (a, b1) = (edge(step), edge(step + 1));
                let t = (a + b1) * 0.5;
                let alt = ((r * r + t * (t + 2. * b)).sqrt() - self.radius).clamp(0., self.top);
                let ray = self.rayleigh * (-alt / 8.).exp();
                let mie = DVec3::splat(self.mie * (-alt / 1.2).exp());
                let extinction = ray + mie + self.ozone * (1. - (alt - 25.).abs() / 15.).max(0.);
                let after = trans * (-extinction * (b1 - a)).exp();
                let weight =
                    (trans - after) * (ray + 0.9 * mie) / extinction.max(DVec3::splat(1e-15));
                direct += weight * sun(t, alt);
                gain += weight;
                trans = after;
            }
            if ground {
                direct += trans * (4. * 0.12 * mu.max(0.)) * sun(length, 0.);
            }
            incident += direct;
            transfer += gain;
            sky += direct * z.max(0.);
            sky_transfer += gain * z.max(0.);
        }
        let n = DVec3::splat(RINGS as f64);
        let multi = incident / (n - transfer);
        (multi, (sky + sky_transfer * multi) / n, sky / n)
    }
}

// The active GPU scene owns the textures. Retain one CPU copy for
// Earth → vacuum → Earth, independent of time, viewpoint or sun angle.
#[derive(Default)]
pub struct Lookup(Option<(Ellipsoid, Atmosphere, Vec<u8>)>);
impl Lookup {
    pub fn get(&mut self, shape: Ellipsoid, params: Atmosphere) -> &[u8] {
        if self
            .0
            .as_ref()
            .is_none_or(|(s, key, _)| *s != shape || *key != params)
        {
            self.0 = Some((shape, params, params.tables()));
        }
        &self.0.as_ref().unwrap().2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spectral_tables_and_cache_isolation() {
        let air = Atmosphere::standard(6371., 100.);
        let mut cache = Lookup::default();
        let shape = crate::bodies::WGS84;
        let table = cache.get(shape, air);
        assert_eq!(table.len(), (WIDTH * HEIGHT * 8) as usize);
        let channel = |x: u32, y: u32, c: usize| {
            let i = 8 * (y * WIDTH + x) as usize + 2 * c;
            f16::from_le_bytes([table[i], table[i + 1]]).to_f64()
        };
        for &bytes in table.as_chunks::<2>().0 {
            let v = f16::from_le_bytes(bytes).to_f64();
            assert!(v.is_finite() && v >= 0.);
        }
        for c in 0..3 {
            assert_eq!(channel(WIDTH - 1, SUN_ROWS - 1, c), 1.);
            assert_eq!(channel(0, SUN_ROWS, c), 0.);
            let sky = channel(2 * SKY_COLS - 1, SUN_ROWS, c);
            let single = channel(3 * SKY_COLS - 1, SUN_ROWS, c);
            assert!(sky > single && single > 0.);
        }
        let ptr = table.as_ptr();
        assert_eq!(cache.get(shape, air).as_ptr(), ptr);
        cache.get(crate::bodies::SPHERE, air);
        assert_eq!(cache.0.as_ref().unwrap().0, crate::bodies::SPHERE);
        let darker = Atmosphere {
            mie: air.mie * 2.,
            ..air
        };
        let old = cache.get(shape, air)[..8].to_owned();
        assert_ne!(&cache.get(shape, darker)[..8], &old);
    }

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
