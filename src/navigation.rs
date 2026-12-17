//! Body-fixed navigation. Coordinates in a lock survive changes of terrain LOD.
use crate::{
    geo::*,
    planet::{BodyDefinition, BodyId},
};
use bevy_math::{DQuat, DVec2};
use std::f64::consts::FRAC_PI_2;

pub const EYE_HEIGHT: f64 = 1.7;

impl BodyDefinition {
    pub fn ceiling(self) -> f64 {
        // Also allow fitting the largest registered body at the narrowest FOV.
        50_000_000_f64.max(5.5 * self.shape.a)
    }

    pub fn overview_height(self, hfov: f64, aspect: f64) -> f64 {
        // Reserve 20% of the short edge for atmosphere and room to drag.
        let slope = 0.8 * (hfov.to_radians() * 0.5).tan() / aspect.max(1.);
        let r = self.shape.a.max(self.shape.b);
        (r / slope.atan().sin() - self.shape.b).min(self.ceiling())
    }
}

pub fn coordinates(input: &str) -> Option<Site> {
    let (lat, lon) = input.split_once(',')?;
    let lat = lat.trim().parse::<f64>().ok()?;
    let lon = lon.trim().parse::<f64>().ok()?;
    ((-90.0..=90.).contains(&lat) && (-180.0..=180.).contains(&lon)).then(|| Site {
        lat: lat.to_radians(),
        lon: lon.to_radians(),
        h: 0.,
    })
}

/// Move the globe under the pointer. Rotate the whole camera basis so that
/// dragging across the pole does not flip screen north.
pub fn drag(p: &mut Pose, shape: Ellipsoid, from: DVec2, to: DVec2, agl: f64) {
    let delta = (to - from) / p.focal();
    if p.pitch > -FRAC_PI_2 + 1e-6 {
        p.yaw -= delta.x;
        p.pitch = (p.pitch + delta.y).clamp(-FRAC_PI_2, FRAC_PI_2);
        return;
    }
    let eye = p.site.ecef(shape);
    let normal = |pixel| {
        let ray = p.ray(pixel);
        shape
            .intersect(eye, ray)
            .map(|t| shape.site(eye + ray * t).enu()[2])
    };
    let [right, top, _] = p.camera();
    let up = p.site.enu()[2];
    let rotation = if p.site.h > shape.a * 0.01
        && let (Some(a), Some(b)) = (normal(from), normal(to))
    {
        DQuat::from_rotation_arc(b, a)
    } else {
        // Close to terrain use metres per pixel. Beyond the limb continue
        // rotating at the central rate instead of freezing at the edge.
        DQuat::from_scaled_axis((top * delta.x + right * delta.y) * (-agl / shape.a))
    };
    let site = Site::from_normal(rotation * up, p.site.h);
    let [east, north, _] = site.enu();
    let heading = rotation * top;
    p.site = site;
    p.yaw = heading.dot(east).atan2(heading.dot(north));
}

pub struct Target {
    body: BodyId,
    pub site: Site,
    pub descending: bool,
    // Relative to the surface on final approach, absolute in orbit.
    distance: f64,
    start: Pose,
    elapsed: f64,
}

impl Target {
    const CENTER_TIME: f64 = 0.8;
    pub fn new(body: BodyDefinition, pose: Pose, site: Site, ground: f64, descend: bool) -> Self {
        Self {
            body: body.layer.body,
            site,
            descending: descend,
            distance: if pose.site.h <= 10000. + ground {
                pose.site.h - ground
            } else if pose.site.h < 20000. {
                (pose.site.h - 2. * ground) / (1. - ground / 10000.)
            } else {
                pose.site.h
            },
            start: pose,
            elapsed: 0.,
        }
    }

    pub fn zoom(&mut self, factor: f64) {
        self.descending = false;
        self.distance = (self.distance * factor).max(EYE_HEIGHT);
    }

    pub fn step(&mut self, p: &mut Pose, dt: f64, ground: f64, body: BodyDefinition) {
        debug_assert_eq!(self.body, body.layer.body);
        let ceiling = body.ceiling();
        self.elapsed += dt;
        let x = (self.elapsed / Self::CENTER_TIME).min(1.);
        let u = x * x * (3. - 2. * x);
        let mut pose = self.start;
        let site = if x < 1. {
            self.start.site.along_arc(self.site, u)
        } else {
            if self.descending {
                self.distance = (self.distance * (-1.35 * dt).exp()).max(EYE_HEIGHT);
                self.descending = self.distance > EYE_HEIGHT;
            }
            self.site
        };
        pose.move_to(site);
        self.distance = self.distance.clamp(EYE_HEIGHT, ceiling);
        p.yaw = pose.yaw;
        p.pitch = self.start.pitch * (1. - u) - FRAC_PI_2 * u;
        p.site = Site {
            h: self.height(ground, ceiling),
            ..site
        };
        self.aim(p, body.shape, 1. - u);
    }

    // In an oblique view a linear pitch change can leave a distant
    // selection above the frame. Track its elevation while recentering.
    fn aim(&self, p: &mut Pose, shape: Ellipsoid, residual: f64) {
        if self.elapsed >= Self::CENTER_TIME || self.start.pitch <= -FRAC_PI_2 + 1e-6 {
            return;
        }
        let target = self.site.ecef(shape);
        let elevation = |pose: Pose| {
            let [east, north, up] = pose.site.enu();
            let (s, c) = pose.yaw.sin_cos();
            let d = target - pose.site.ecef(shape);
            d.dot(up).atan2(d.dot(east * s + north * c))
        };
        let offset = self.start.pitch - elevation(self.start);
        p.pitch = (elevation(*p) + residual * offset).clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    pub fn height(&self, ground: f64, ceiling: f64) -> f64 {
        let weight = (2. - self.distance / 10000.).clamp(0., 1.);
        (self.distance + weight * ground).clamp(ground + EYE_HEIGHT, ceiling)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bodies::*,
        flight::{Flight, Input, simulation},
        surface::Surface,
    };

    #[test]
    fn physical_window_to_internal_pixels() {
        for (w, h, x, y) in [
            (2400, 1000, 400., 0.),
            (1600, 1600, 0., 300.),
            (3200, 2000, 0., 0.),
        ] {
            let view = Viewport::new(w, h);
            let origin = DVec2::new(x, y);
            assert_eq!(view.pixel(origin), Some(DVec2::ZERO));
            assert_eq!(view.pixel(origin + view.size * 0.5), Some(CENTER));
            assert!(view.pixel(origin + view.size).is_none());
            assert!(view.pixel(origin - DVec2::ONE).is_none());
        }
        assert!(Viewport::new(0, 1000).pixel(CENTER).is_none());
    }

    #[test]
    fn overview_fits_short_axis_and_scales_with_body() {
        for body in [EARTH, DRY] {
            for hfov in [35., 60., 90.] {
                for aspect in [0.6, 1., 1.6, 2.4] {
                    let h = body.overview_height(hfov, aspect);
                    let radius = body.shape.a;
                    let fraction = (radius / (body.shape.b + h)).asin().tan() * aspect.max(1.)
                        / (hfov.to_radians() * 0.5).tan();
                    assert!(fraction < 1. && h <= body.ceiling());
                    if h < body.ceiling() {
                        assert!((fraction - 0.8).abs() < 1e-10);
                    }
                }
            }
        }
        assert!(DRY.overview_height(60., 1.6) < EARTH.overview_height(60., 1.6));
    }

    #[test]
    fn drag_through_poles_and_date_line() {
        for (lat, lon, delta) in [
            (89., 0., DVec2::Y),
            (-89., 0., -DVec2::Y),
            (0., 179., -DVec2::X),
        ] {
            let mut p = Pose::new(36e6, -90.);
            p.site = coordinates(&format!("{lat},{lon}")).unwrap();
            p.site.h = 36e6;
            let old = p.camera()[1];
            let point = Site { h: 0., ..p.site }.ecef(WGS84);
            let to = CENTER + delta * 12.;
            drag(&mut p, WGS84, CENTER, to, 36e6);
            assert!(p.site.lon.abs() > 3.);
            assert!(p.camera()[1].dot(old) > 0.99);
            assert!(p.project(WGS84, point).unwrap().distance(to) < 1.);
        }
    }

    #[test]
    fn numeric_entry_rejects_invalid_coordinates() {
        for text in ["", "0", "NaN,0", "1,inf", "-91,45", "0,180.1", "1,2,3"] {
            assert!(coordinates(text).is_none());
        }
        let site = coordinates(" -90, 180 ").unwrap();
        assert_eq!(site.lat, -FRAC_PI_2);
        assert_eq!(site.lon, std::f64::consts::PI);
    }

    #[test]
    fn signed_crater_pick_and_zoom_interrupt() {
        let mut app = simulation(DRY, None, None);
        let mut f = app.world_mut().resource_mut::<Flight>();
        f.globe();
        f.pose.site = Site {
            h: f.pose.site.h,
            ..crate::routes::landing(DRY)
        };
        app.update();
        let pose = app.world().resource::<Flight>().pose;
        let surface = app.world().non_send_resource::<Surface>();
        let hit = surface.pick(pose, CENTER).unwrap();
        assert!((hit.h + 1450.).abs() < 0.01);
        assert!(surface.pick(pose, DVec2::ZERO).is_none());
        app.world_mut().resource_mut::<Flight>().lock(hit, true);
        app.world_mut().resource_mut::<Input>().dt = 0.1;
        for _ in 0..24 {
            app.update();
        }
        let mut f = app.world_mut().resource_mut::<Flight>();
        let h = f.pose.site.h;
        f.zoom(-1.);
        app.update();
        let mut f = app.world_mut().resource_mut::<Flight>();
        assert!(f.pose.site.h > h && !f.target.as_ref().unwrap().descending);
        f.zoom(200.);
        app.update();
        let f = app.world().resource::<Flight>();
        assert!((f.pose.site.h + 1448.3).abs() < 0.01);
        assert_eq!(f.pose.site.h, f.ground + EYE_HEIGHT);
        app.world_mut().resource_mut::<Flight>().switch(CHECK);
        app.update();
        assert!(app.world().resource::<Flight>().target.is_none());
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn oblique_sea_pick_stays_in_frame() {
        let mut surface = Surface::new(EARTH, None);
        let mut p = Pose::new(10_000., -4.);
        p.site.lon = -135_f64.to_radians();
        surface.settle(p);
        let pixel = CENTER + DVec2::new(430., 80.);
        let site = surface.pick(p, pixel).unwrap();
        assert!(
            site.h.abs() < 1e-5 && surface.query(site).unwrap().cover == crate::water::Cover::Ocean
        );
        assert!(surface.pick(p, CENTER - DVec2::Y * 400.).is_none());
        let mut target = Target::new(EARTH, p, site, 0., false);
        for _ in 0..60 {
            target.step(&mut p, 1. / 60., 0., EARTH);
            let screen = p.project(WGS84, site.ecef(WGS84)).unwrap();
            assert!((screen - CENTER).abs().cmplt(CENTER).all(), "{screen:?}");
        }
        assert!(p.project(WGS84, site.ecef(WGS84)).unwrap().distance(CENTER) < 1e-6);
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn retarget_fuji_to_wenchang_then_return() {
        let mut app = simulation(EARTH, None, None);
        app.world_mut().resource_mut::<Flight>().globe();
        app.world_mut().resource_mut::<Input>().dt = 0.1;
        app.update();
        for (text, steps) in [("35.3606,138.7274", 37), ("19.614,110.951", 137)] {
            let site = coordinates(text).unwrap();
            app.world_mut().resource_mut::<Flight>().jump(site);
            for _ in 0..steps {
                app.update();
                let f = app.world().resource::<Flight>();
                assert!(f.pose.site.h >= f.ground + EYE_HEIGHT);
                assert_eq!(f.target.as_ref().unwrap().site, site);
                let horizontal = Site {
                    h: 0.,
                    ..f.pose.site
                };
                assert!(horizontal.ecef(WGS84).distance(site.ecef(WGS84)) < 0.1);
            }
        }
        let mut f = app.world_mut().resource_mut::<Flight>();
        assert_eq!(f.pose.site.h, f.ground + EYE_HEIGHT);
        f.overview(None);
        assert!(f.target.is_none() && f.pose.site.h > 1e7);
    }
}
