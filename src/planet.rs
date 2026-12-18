//! Body-fixed coordinates in metres, geodetic latitude and east longitude in radians.
//! Each source, CPU cut and vertex table is owned by exactly one elevation layer.
use crate::{atmosphere::Atmosphere, geo::*};
use bevy_math::{DQuat, DVec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BodyId([u8; 32]);

impl BodyId {
    pub const fn new(name: &str) -> Self {
        let mut bytes = [0; 32];
        let mut i = 0;
        while i < name.len() {
            bytes[i] = name.as_bytes()[i];
            i += 1;
        }
        Self(bytes)
    }
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap().trim_end_matches('\0')
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dataset {
    Survey,
    Relief { seed: u32 },
    Analytic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElevationLayer {
    pub body: BodyId,
    pub dataset: Dataset,
    pub version: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    pub atmosphere: Option<Atmosphere>,
    pub clouds_km: Option<[f64; 2]>,
    pub water_m: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Material {
    Mapped { origin: Site },
    Regolith,
    Calibration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spin {
    pub epoch: f64,
    pub pole: DVec3,
    pub phase: f64,
    /// Signed seconds per revolution. Zero denotes a stationary body.
    pub period: f64,
}

impl Spin {
    pub const STILL: Self = Self {
        epoch: 0.,
        pole: DVec3::Z,
        phase: 0.,
        period: 0.,
    };

    pub fn angle(self, seconds: f64) -> f64 {
        if self.period == 0. {
            return self.phase;
        }
        self.phase + std::f64::consts::TAU * ((seconds - self.epoch) % self.period / self.period)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Frame {
    Body,
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lighting {
    Manual,
    /// Keep the chosen solar declination and advance from this body-fixed direction.
    Relative {
        epoch: f64,
        sun: DVec3,
    },
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Star {
    Fixed(DVec3),
    Solar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyDefinition {
    pub spin: Spin,
    pub star: Star,
    pub layer: ElevationLayer,
    pub shape: Ellipsoid,
    pub material: Material,
    pub environment: Environment,
    pub min_height: f64,
}

impl BodyDefinition {
    pub fn name(&self) -> &str {
        self.layer.body.as_str()
    }
    pub fn analytic(self) -> bool {
        self.layer.dataset == Dataset::Analytic
    }
    pub fn state(self, seconds: f64, lighting: Lighting, manual: DVec3) -> BodyState {
        let angle = self.spin.angle(seconds);
        let rotation =
            DQuat::from_rotation_arc(DVec3::Z, self.spin.pole) * DQuat::from_rotation_z(angle);
        let sun = match lighting {
            Lighting::Manual => manual,
            Lighting::Relative { epoch, sun } => {
                // Evaluate from the anchor, never from the previous frame. The
                // Sun also moves in space over the course of a solar day.
                let mut delta = self.spin.angle(epoch) - angle;
                if self.star == Star::Solar {
                    let right_ascension = |t| {
                        let s = self.star.direction(t);
                        s.y.atan2(s.x)
                    };
                    delta += right_ascension(seconds) - right_ascension(epoch);
                }
                DQuat::from_rotation_z(delta) * sun
            }
            Lighting::Date => rotation.inverse() * self.star.direction(seconds),
        };
        BodyState { rotation, sun }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyState {
    /// Body to space. Origin is always the active body's centre.
    pub rotation: DQuat,
    /// Resolved body-fixed direction, including for shadow culling.
    pub sun: DVec3,
}

impl BodyState {
    pub fn hold_in_space(self, previous: Self, pose: &mut Pose) {
        // The pole is fixed in space. The relative rotation is exactly
        // about local +Z, so longitude transports the entire ENU basis,
        // even at a pole or when looking straight down.
        if self.rotation != previous.rotation {
            let x = (self.rotation.inverse() * previous.rotation) * DVec3::X;
            pose.site.lon = wrap(pose.site.lon + x.y.atan2(x.x));
        }
    }
}

pub fn wrap(angle: f64) -> f64 {
    angle.sin().atan2(angle.cos())
}

// View origin snapped in body-fixed space. The camera correction is applied
// only after subtracting this origin in double precision.
pub struct BodyView {
    pub body: BodyDefinition,
    pub pose: Pose,
    pub origin: DVec3,
}
impl BodyView {
    pub fn new(body: BodyDefinition, pose: Pose, ground: f64) -> Self {
        let origin = crate::terrain::mesh_origin(body.shape, pose.site, ground);
        Self { body, pose, origin }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bodies::*, clock::parse_utc};
    use std::f64::consts::FRAC_PI_2;

    #[test]
    fn signed_period_epoch_phase_and_pole() {
        for period in [4., -4., 0.] {
            let body = BodyDefinition {
                spin: Spin {
                    epoch: -10.,
                    phase: FRAC_PI_2,
                    period,
                    pole: DVec3::Y,
                },
                ..CHECK
            };
            let state = |dt| body.state(-10. + dt, Lighting::Date, DVec3::Y);
            let start = state(0.);
            assert!((start.rotation * DVec3::Z).distance(DVec3::Y) < 1e-12);
            assert!((start.rotation * DVec3::X).distance(-DVec3::Z) < 1e-12);
            let expected = if period == 0. {
                -DVec3::Z
            } else {
                -period.signum() * DVec3::X
            };
            assert!((state(1.).rotation * DVec3::X).distance(expected) < 1e-12);
            assert!((state(4.).rotation * DVec3::X).distance(-DVec3::Z) < 1e-12);
            assert!((state(1.).rotation * state(1.).sun).distance(DVec3::X) < 1e-12);
            assert_eq!(body.state(1., Lighting::Manual, DVec3::Y).sun, DVec3::Y);
        }
    }

    #[test]
    fn equinox_noon_midnight_and_solstices() {
        let sun = |date| {
            EARTH
                .state(parse_utc(date).unwrap(), Lighting::Date, DVec3::ZERO)
                .sun
        };
        let noon = sun("2026-03-20T12:00:00Z");
        assert!(noon.x > 0.999 && noon.z.abs() < 0.004);
        assert!(sun("2026-03-20T18:00:00Z").y < -0.999);
        assert!(sun("2026-03-21T00:00:00Z").x < -0.999);
        assert!((sun("2026-06-21T12:00:00Z").z.asin().to_degrees() - 23.44).abs() < 0.03);
        assert!((sun("2026-12-21T12:00:00Z").z.asin().to_degrees() + 23.44).abs() < 0.03);
    }

    #[test]
    fn space_camera_preserves_eye_rays_and_horizon_at_poles() {
        for body in [DRY, EARTH] {
            let a = body.state(10., Lighting::Date, DVec3::X);
            let b = body.state(20100., Lighting::Date, DVec3::X);
            for lat in [-FRAC_PI_2, 0., 1.2, FRAC_PI_2] {
                let mut p = crate::routes::preset(body, 5);
                p.site.lat = lat;
                let old = p;
                b.hold_in_space(a, &mut p);
                assert!(
                    (a.rotation * old.site.ecef(body.shape))
                        .distance(b.rotation * p.site.ecef(body.shape))
                        < 1e-6
                );
                for (x, y) in old.camera().into_iter().zip(p.camera()) {
                    assert!((a.rotation * x).distance(b.rotation * y) < 1e-12);
                }
                for pixel in [CENTER * 0.4, CENTER * 1.6] {
                    let hit = |p: Pose| {
                        body.shape
                            .intersect(p.site.ecef(body.shape), p.ray(pixel))
                            .is_some()
                    };
                    assert_eq!(hit(p), hit(old));
                }
            }
        }
    }
}
