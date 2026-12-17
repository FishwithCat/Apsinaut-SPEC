use bevy_math::DVec3;

pub const WIDTH: u32 = 1600;
pub const HEIGHT: u32 = 1000;
pub const HFOV: f64 = 60.;
pub const R: f64 = 6_371_000.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Earth {
    pub a: f64,
    pub b: f64,
}
pub const WGS84: Earth = Earth {
    a: 6_378_137.,
    b: 6_378_137. * (1. - 1. / 298.257223563),
};
pub const SPHERE: Earth = Earth { a: R, b: R };

// Radians, geodetic latitude, ellipsoidal height in metres.
#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub lat: f64,
    pub lon: f64,
    pub h: f64,
}

impl Site {
    pub fn summit(h: f64) -> Self {
        Self {
            lat: 19.42_f64.to_radians(),
            lon: (-155.28_f64).to_radians(),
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
    pub fn ecef(self, earth: Earth) -> DVec3 {
        let up = self.enu()[2];
        let axes = DVec3::new(earth.a, earth.a, earth.b);
        axes * axes * up / (axes * up).length() + self.h * up
    }
}

impl Earth {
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

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub site: Site,
    pub photo: Photo,
    pub yaw: f64,
    pub pitch: f64,
    pub sun: DVec3,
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
    #[test]
    fn geodetic_round_trip() {
        for earth in [WGS84, SPHERE] {
            for lat in [-90., -89.9999, 0., 19.42, 89.99, 90.] as [f64; 6] {
                for lon in [-180., -155.28, 0., 179.99999, 180.] as [f64; 5] {
                    for h in [-50., 1.7, 10000., 400000., 800000.] {
                        let site = Site {
                            lat: lat.to_radians(),
                            lon: lon.to_radians(),
                            h,
                        };
                        let p = site.ecef(earth);
                        let back = earth.site(p);
                        assert!(back.ecef(earth).distance(p) < 0.01);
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
