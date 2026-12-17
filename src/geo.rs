use bevy_math::{DQuat, DVec2, DVec3};

pub const WIDTH: u32 = 1600;
pub const HEIGHT: u32 = 1000;
pub const HFOV: f64 = 60.;
pub const CENTER: DVec2 = DVec2::new(WIDTH as f64 / 2., HEIGHT as f64 / 2.);

/// Physical window pixels. The camera always sees the aspect of the inset.
pub struct Viewport {
    pub origin: DVec2,
    pub size: DVec2,
}
impl Viewport {
    pub fn new(width: u32, height: u32) -> Self {
        let window = DVec2::new(width as f64, height as f64);
        let size = CENTER * (window / CENTER).min_element();
        Self {
            origin: (window - size) * 0.5,
            size,
        }
    }
    pub fn pixel(&self, cursor: DVec2) -> Option<DVec2> {
        let local = cursor - self.origin;
        (local.cmpge(DVec2::ZERO).all() && local.cmplt(self.size).all())
            .then(|| local / self.size * 2. * CENTER)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ellipsoid {
    pub a: f64,
    pub b: f64,
}
// Radians, geodetic latitude, ellipsoidal height in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Site {
    pub lat: f64,
    pub lon: f64,
    pub h: f64,
}

impl Site {
    pub fn along_arc(self, target: Site, u: f64) -> Site {
        let a = self.enu()[2];
        let b = target.enu()[2];
        // Normalized interpolation also preserves sub-metre movements
        // where from_rotation_arc would round the rotation to identity.
        let up = if a.dot(b) > 0.99999 {
            a.lerp(b, u).normalize()
        } else {
            DQuat::IDENTITY.slerp(DQuat::from_rotation_arc(a, b), u) * a
        };
        Site::from_normal(up, self.h + (target.h - self.h) * u)
    }

    pub fn from_normal(up: DVec3, h: f64) -> Self {
        Self {
            lat: up.z.atan2(up.x.hypot(up.y)),
            lon: up.y.atan2(up.x),
            h,
        }
    }

    pub fn enu(self) -> [DVec3; 3] {
        let (s, c) = self.lon.sin_cos();
        let (sl, cl) = self.lat.sin_cos();
        let east = DVec3::new(-s, c, 0.);
        let up = DVec3::new(cl * c, cl * s, sl);
        [east, up.cross(east), up]
    }
    pub fn ecef(self, shape: Ellipsoid) -> DVec3 {
        let up = self.enu()[2];
        let axes = DVec3::new(shape.a, shape.a, shape.b);
        axes * axes * up / (axes * up).length() + self.h * up
    }
}

impl Ellipsoid {
    /// Nearest forward hit in metres. Use the product of roots to avoid
    /// cancellation for downward rays just above the surface.
    pub fn intersect(self, eye: DVec3, ray: DVec3) -> Option<f64> {
        let axes = DVec3::new(self.a, self.a, self.b);
        let o = eye / axes;
        let v = ray / axes;
        let a = v.length_squared();
        let b = -o.dot(v);
        let c = o.length_squared() - 1.;
        let d = b * b - a * c;
        if d < 0. {
            return None;
        }
        let far = b + d.sqrt();
        if far <= 0. {
            return None;
        }
        Some(if c >= 0. { c / far } else { far / a })
    }

    // Iterate geodetic latitude, then project the residual along the normal.
    // Avoid division by cos(latitude) at the poles.
    pub fn site(self, p: DVec3) -> Site {
        let rho = p.x.hypot(p.y);
        let e2 = 1. - (self.b / self.a).powi(2);
        let mut lat = p.z.atan2(rho * (1. - e2));
        for _ in 0..6 {
            let s = lat.sin();
            lat = (p.z + self.a * e2 * s / (1. - e2 * s * s).sqrt()).atan2(rho);
        }
        let mut site = Site {
            lat,
            lon: p.y.atan2(p.x),
            h: 0.,
        };
        site.h = (p - site.ecef(self)).dot(site.enu()[2]);
        site
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Photo {
    pub ev: f64,
    pub hfov: f64,
    pub clear: bool,
}

impl Default for Photo {
    fn default() -> Self {
        Self {
            ev: 0.,
            hfov: HFOV,
            clear: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub site: Site,
    pub photo: Photo,
    pub yaw: f64,
    pub pitch: f64,
    pub sun: DVec3,
}
impl Pose {
    pub fn focal(self) -> f64 {
        CENTER.x / (0.5 * self.photo.hfov.to_radians()).tan()
    }
    pub fn ray(self, pixel: DVec2) -> DVec3 {
        let [right, up, forward] = self.camera();
        let offset = (pixel - CENTER) / self.focal();
        (forward + right * offset.x - up * offset.y).normalize()
    }
    pub fn project(self, shape: Ellipsoid, point: DVec3) -> Option<DVec2> {
        let [right, up, forward] = self.camera();
        let delta = point - self.site.ecef(shape);
        let z = delta.dot(forward);
        (z > 0.).then(|| CENTER + DVec2::new(delta.dot(right), -delta.dot(up)) * (self.focal() / z))
    }

    /// Parallel transport the local heading, including at a pole where
    /// the geographic north basis may reverse in a single step.
    pub fn move_to(&mut self, site: Site) {
        let [e, n, u] = self.site.enu();
        let [east, north, up] = site.enu();
        let (s, c) = self.yaw.sin_cos();
        let heading = DQuat::from_rotation_arc(u, up) * (n * c + e * s);
        self.yaw = heading.dot(east).atan2(heading.dot(north));
        self.site = site;
    }

    pub fn camera(self) -> [DVec3; 3] {
        let [east, north, up] = self.site.enu();
        let (s, c) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let right = east * c - north * s;
        let forward = (north * c + east * s) * cp + up * sp;
        [right, right.cross(forward), forward]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bodies::*;
    #[test]
    fn geodetic_round_trip() {
        for shape in [WGS84, SPHERE, DRY.shape] {
            for lat in [-90., -89.9999, 0., 19.42, 89.99, 90.] as [f64; 6] {
                for lon in [-180., -155.28, 0., 179.99999, 180.] as [f64; 5] {
                    for h in [-50., 1.7, 10000., 400000., 800000., 36e6, 50e6] {
                        let site = Site {
                            lat: lat.to_radians(),
                            lon: lon.to_radians(),
                            h,
                        };
                        let p = site.ecef(shape);
                        let back = shape.site(p);
                        assert!(back.ecef(shape).distance(p) < 0.01);
                        assert!((back.h - h).abs() < 0.01);
                    }
                }
            }
        }
        assert_eq!(
            Site {
                lat: 0.,
                lon: 0.,
                h: 0.
            }
            .ecef(WGS84),
            DVec3::X * 6378137.
        );
        assert!((Site::summit(0.).ecef(WGS84).length() - 6375790.).abs() < 100.);
    }
}
