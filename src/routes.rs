use crate::{bodies::*, geo::*, planet::BodyDefinition};
use bevy_math::DVec3;
pub const END: f64 = 120.;
pub fn smooth(t: f64) -> f64 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

// Shape-preserving cubic interpolation with a shared slope at each key.
// The height profile has zero velocity where it meets the ground and orbit.
fn height(t: f64) -> f64 {
    let keys = [
        (15., 1.7, 0.),
        (35., 10000., 1200.),
        (42., 30000., 5000.),
        (48., 100000., 22000.),
        (55., 400000., 0.),
    ];
    for pair in keys.windows(2) {
        let [(a, h, v), (b, k, w)] = [pair[0], pair[1]];
        if t <= b {
            let x = ((t - a) / (b - a)).clamp(0., 1.);
            return h + (k - h) * smooth(x) + (b - a) * x * (1. - x) * ((1. - x) * v - x * w);
        }
    }
    400000.
}

pub fn demo(t: f64) -> Pose {
    route(t, EARTH)
}

fn leg(t: f64) -> f64 {
    if t <= 75. {
        t
    } else {
        55. * ((115. - t) / 40.).max(0.)
    }
}
// Use a nominal summit height for selecting the cut, then resolve the
// surface-relative part of the route against this frame's actual triangles.
pub const SUMMIT: f64 = 1161.;
pub fn route(t: f64, body: BodyDefinition) -> Pose {
    let leg = leg(t);
    let mut pose = Pose::new(
        height(leg),
        -8. + 10. * smooth(leg / 15.) - 92. * smooth((leg - 15.) / 40.)
            + 70.2 * smooth((t - 55.) / 20.) * (1. - smooth((t - 75.) / 10.)),
    );
    if body.analytic() {
        pose.site.lon += 18. * smooth(leg / 15.) / (R * pose.site.lat.cos());
        return pose;
    }
    // Walk along the western rim. Preserve the absolute 10 km and orbital keys.
    let origin = landing(body);
    let radius = if body == EARTH { R } else { body.shape.a };
    let walk = smooth(leg / 15.);
    pose.site.lat = origin.lat + 18. * walk / radius;
    pose.site.lon = origin.lon + (1.2 + 1.6 * walk) / (radius * origin.lat.cos());
    pose.site.h += (if body == EARTH { SUMMIT } else { -1450. }) * (1. - smooth((leg - 15.) / 20.));
    pose.yaw = 70_f64.to_radians() * (1. - smooth((leg - 15.) / 40.));
    pose.pitch -= (6. * (1. - walk) + 5. * (std::f64::consts::PI * walk).sin()).to_radians();
    if body != EARTH {
        pose.pitch += (16. * (1. - smooth((leg - 10.) / 14.))).to_radians();
        pose.pitch -= ((body.shape.a / (body.shape.a + 400000.)).acos() - 19.8_f64.to_radians())
            * smooth((t - 55.) / 20.)
            * (1. - smooth((t - 75.) / 10.));
    }
    let [east, north, up] = origin.enu();
    pose.sun = (-0.49 * east + 0.09 * north + up).normalize();
    pose
}

pub fn landing(body: BodyDefinition) -> Site {
    if body == EARTH {
        ORIGIN
    } else {
        Site {
            lat: 0.,
            lon: 0.,
            h: 0.,
        }
    }
}

pub fn preset(body: BodyDefinition, key: u8) -> Pose {
    let (time, pitch) = match key {
        1 => return route(0., body),
        7 => {
            let mut p = route(0., body);
            let [e, n, u] = p.site.enu();
            let (s, c) = 9_f64.to_radians().sin_cos();
            let (sa, ca) = 115_f64.to_radians().sin_cos();
            p.sun = (e * sa + n * ca) * c + u * s;
            return p;
        }
        8 => {
            let mut p = route(55., body);
            if body != EARTH {
                p.site = Site {
                    lat: 0.005,
                    lon: 0.018,
                    h: 6500.,
                };
                p.pitch = -1.3;
                return p;
            }
            p.site = Site {
                lat: 19.61_f64.to_radians(),
                lon: (-155.92_f64).to_radians(),
                h: 4100.,
            };
            p.yaw = 251_f64.to_radians();
            p.pitch = -24_f64.to_radians();
            let [e, n, u] = p.site.enu();
            p.sun = (-0.87 * e - 0.17 * n + 0.48 * u).normalize();
            return p;
        }
        2 => (35., -4.),
        3 => (42., -6.),
        4 => return route(55., body),
        5 => (75., -19.8),
        6 => (75., -27.3),
        _ => unreachable!(),
    };
    let mut p = route(time, body);
    p.pitch = f64::to_radians(pitch);
    if key == 6 {
        p.site.h = 800000.;
    }
    if body != EARTH && matches!(key, 5 | 6) {
        p.pitch = -(body.shape.a / (body.shape.a + p.site.h)).acos();
    }
    if key == 5 && !body.analytic() {
        let [east, north, up] = p.site.enu();
        let (s, c) = (-19.46_f64).to_radians().sin_cos();
        let (sa, ca) = (-6_f64).to_radians().sin_cos();
        p.sun = (east * sa + north * ca) * c + up * s;
    }
    p
}

// Surveyed western rim, metres north/east of ORIGIN. Turn inland at
// the southern slump, then pass through G1 and follow the lip north.
pub const WALK_END: f64 = 140.;
pub fn rim_walk(t: f64, sun: DVec3) -> Pose {
    let north = -68. + 196. * (t / WALK_END).clamp(0., 1.);
    let east = 1.2 - 15. * (1. - smooth((north + 68.) / 55.)) - 5. * smooth(north / 35.)
        + 16. * smooth((north - 62.) / 66.);
    let mut p = demo(0.);
    p.site.lat += north / R;
    p.site.lon = ORIGIN.lon + east / (R * ORIGIN.lat.cos());
    p.yaw = (70. - 26. * (north / 21.).sin()).to_radians();
    p.pitch = (-14. - 6. * (north / 14.).sin()).to_radians();
    p.sun = sun;
    p
}

pub fn place(p: &mut Pose, ground: f64, t: f64) {
    p.site.h = height(leg(t)) + ground * (1. - smooth((leg(t) - 15.) / 20.));
}

// Identical local yaw, pitch, solar direction and AGL for paired captures.
// Use the mesh under the camera as the vertical datum even at orbital scale.
pub const COMPARE_END: f64 = 32.;
pub fn compare(t: f64, body: BodyDefinition) -> (Pose, f64) {
    let mut p = route(0., body);
    let u = smooth(((t - COMPARE_END * 0.5).abs() - 1.5) / 13.5);
    let agl = 1.7 + 399_998.3 * (8.5 * u).exp_m1() / 8.5_f64.exp_m1();
    p.site.h += agl - 1.7;
    p.yaw = (52. + 43. * (smooth((t - 10.) / 12.) - smooth((t - 23.) / 8.))).to_radians();
    let tilt = smooth((u - 0.08) / 0.85);
    // At 400 km the limb of a small body can fall below the frame.
    // Retain the paired 36 degree dip until it would leave < 3 degrees
    // of ground in the 60 degree horizontal field of view.
    let dip = (body.shape.a / (body.shape.a + 400_000.))
        .acos()
        .to_degrees();
    let lift = 90. - 36f64.max(dip - 17.);
    p.pitch = (1.5 - 91.5 * tilt + lift * smooth((u - 0.88) / 0.12)).to_radians();
    let [east, north, up] = p.site.enu();
    p.sun = (-0.7 * east + 0.25 * north + 0.62 * up).normalize();
    (p, agl)
}

#[test]
fn small_body_limb_is_inside_comparison_frame() {
    let mut catalog = Catalog::default();
    catalog
        .extend("small,500000,314,1,0\ntiny,100000,314,1,0")
        .unwrap();
    for id in ["small", "tiny"] {
        let body = catalog.get(id).unwrap();
        let (pose, agl) = compare(0., body);
        let dip = (body.shape.a / (body.shape.a + agl)).acos();
        let half_fov =
            ((pose.photo.hfov.to_radians() * 0.5).tan() * HEIGHT as f64 / WIDTH as f64).atan();
        assert!(pose.pitch - half_fov < -dip && -dip < pose.pitch + half_fov);
    }
}
