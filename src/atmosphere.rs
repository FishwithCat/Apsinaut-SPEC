// Optical transmission from a point in the atmosphere to the sun. Sample
// height quadratically to resolve the dense lower layers. The table assumes
// a local mean radius; the camera ray itself uses the WGS84 quadratic.
use bevy_math::DVec3;

pub const WIDTH: u32 = 384;
pub const HEIGHT: u32 = 128;

fn transmission(h: f64, mu: f64) -> DVec3 {
    let r = 6371. + h;
    let b = r * mu;
    if b < 0. && b * b > h * (r + 6371.) {
        return DVec3::ZERO;
    }
    let length = (b * b + (100. - h) * (6471. + r)).sqrt() - b;
    let mut depth = DVec3::ZERO;
    for i in 0..96 {
        let t = (i as f64 + 0.5) * length / 96.;
        let alt = (r * r + t * (t + 2. * b)).sqrt() - 6371.;
        let ozone = (1. - (alt - 25.).abs() / 15.).max(0.);
        depth += DVec3::new(0.0058, 0.0135, 0.0331) * (-alt / 8.).exp()
            + DVec3::splat(0.0044 * (-alt / 1.2).exp())
            + DVec3::new(0.00065, 0.00188, 0.000085) * ozone;
    }
    (-depth * length / 96.).exp()
}

pub fn sunlight() -> Vec<u8> {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        let h = 100. * (y as f64 / (HEIGHT - 1) as f64).powi(2);
        // Every row begins at its own horizon. Never interpolate across
        // the shadow boundary, where transmission is discontinuous.
        let horizon = -(h * (12742. + h)).sqrt() / (6371. + h);
        for x in 0..WIDTH {
            let u = x as f64 / (WIDTH - 1) as f64;
            let mu = (horizon + (1. - horizon) * u * u).max(horizon + 1e-10);
            let rgb = transmission(h, mu);
            pixels.extend(rgb.to_array().map(|v| (255. * v).round() as u8));
            pixels.push(255);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eclipse_and_extinction() {
        assert_eq!(transmission(0., -0.1), DVec3::ZERO);
        assert!(transmission(80., -0.1).x > 0.9);
        assert_eq!(transmission(100., 1.), DVec3::ONE);
        let sunset = transmission(0., 0.);
        assert!(sunset.x > sunset.y && sunset.y > sunset.z);
        assert!(transmission(0., 1.).cmpgt(sunset).all());
    }
}
