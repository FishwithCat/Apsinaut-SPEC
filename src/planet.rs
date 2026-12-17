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
pub struct BodyDefinition {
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
    pub fn state(self, pose: Pose) -> BodyState {
        BodyState {
            center: DVec3::ZERO,
            rotation: DQuat::IDENTITY,
            sun: pose.sun,
        }
    }
}

pub struct BodyState {
    pub center: DVec3,
    pub rotation: DQuat,
    pub sun: DVec3,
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
