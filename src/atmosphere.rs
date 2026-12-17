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
            include_str!("air.wgsl")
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
