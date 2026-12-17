use crate::{
    geo::*,
    surface::{ORIGIN, Surface},
};
use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_math::DVec3;
use std::{
    f64::consts::FRAC_PI_2,
    fs,
    io::{self, Write},
};

pub const END: f64 = 120.;
fn smooth(t: f64) -> f64 {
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
    route(t, WGS84)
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
const SUMMIT: f64 = 1161.;
pub fn route(t: f64, earth: Earth) -> Pose {
    let leg = leg(t);
    let mut pose = Pose::new(
        height(leg),
        -8. + 10. * smooth(leg / 15.) - 92. * smooth((leg - 15.) / 40.)
            + 70.2 * smooth((t - 55.) / 20.) * (1. - smooth((t - 75.) / 10.)),
    );
    if earth == SPHERE {
        pose.site.lon += 18. * smooth(leg / 15.) / (R * pose.site.lat.cos());
        return pose;
    }
    // Walk along the western rim. Preserve the absolute 10 km and orbital keys.
    let origin = ORIGIN;
    let walk = smooth(leg / 15.);
    pose.site.lat = origin.lat + 18. * walk / R;
    pose.site.lon = origin.lon + (1.2 + 1.6 * walk) / (R * origin.lat.cos());
    pose.site.h += SUMMIT * (1. - smooth((leg - 15.) / 20.));
    pose.yaw = 70_f64.to_radians() * (1. - smooth((leg - 15.) / 40.));
    pose.pitch -= (6. * (1. - walk) + 5. * (std::f64::consts::PI * walk).sin()).to_radians();
    let [east, north, up] = origin.enu();
    pose.sun = (-0.49 * east + 0.09 * north + up).normalize();
    pose
}

pub fn preset(earth: Earth, key: u8) -> Pose {
    let (time, pitch) = match key {
        1 => return route(0., earth),
        7 => {
            let mut p = route(0., earth);
            let [e, n, u] = p.site.enu();
            let (s, c) = 9_f64.to_radians().sin_cos();
            let (sa, ca) = 115_f64.to_radians().sin_cos();
            p.sun = (e * sa + n * ca) * c + u * s;
            return p;
        }
        8 => {
            let mut p = route(55., earth);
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
        4 => return route(55., earth),
        5 => (75., -19.8),
        6 => (75., -27.3),
        _ => unreachable!(),
    };
    let mut p = route(time, earth);
    p.pitch = f64::to_radians(pitch);
    if key == 6 {
        p.site.h = 800000.;
    }
    if key == 5 && earth == WGS84 {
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

const LEGACY: &str =
    "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z";
pub const HEADER: &str = "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z,ev,hfov_deg,clear";
pub fn write_sample(out: &mut impl Write, t: f64, p: Pose) -> io::Result<()> {
    let Site { lat, lon, h } = p.site;
    writeln!(
        out,
        "{t},{lat},{lon},{h},{},{},{},{},{},{},{},{}",
        p.yaw, p.pitch, p.sun.x, p.sun.y, p.sun.z, p.photo.ev, p.photo.hfov, p.photo.clear as u8
    )
}

pub struct Track(Vec<(f64, Pose)>);
impl Track {
    pub fn load(path: &str) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        Self::parse(&text)
    }

    pub fn tour(name: &str) -> Result<Self, String> {
        let duration = match name {
            "sunset" => 12,
            "scan" => 20,
            _ => return Err(format!("unknown tour {name}")),
        };
        let mut samples = Vec::new();
        for i in 0..=duration * 30 {
            let t = i as f64 / 30.;
            let u = smooth(t / duration as f64);
            let mut p = preset(WGS84, 5);
            if name == "sunset" {
                let up = p.site.enu()[2];
                let horizontal = (p.sun - up * up.dot(p.sun)).normalize();
                let (s, c) = (-17.46 - 4. * u).to_radians().sin_cos();
                p.sun = horizontal * c + up * s;
            } else {
                p = preset(WGS84, 6);
                p.site.h = 200_000. + 600_000. * u;
                p.pitch = -(R / (R + p.site.h)).acos();
                p.yaw = (u - 0.5) * 1.4;
            }
            samples.push((t, p));
        }
        Ok(Self(samples))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        let legacy = match lines.next() {
            Some(LEGACY) => true,
            Some(HEADER) => false,
            _ => return Err("incorrect replay header".into()),
        };
        let mut samples = vec![];
        let mut last = -1.;
        for (i, line) in lines.enumerate() {
            let invalid = || format!("bad sample at line {}", i + 2);
            let v: Vec<f64> = line
                .split(',')
                .map(str::parse)
                .collect::<Result<_, _>>()
                .map_err(|_| invalid())?;
            let photo = match (&v[..], legacy) {
                ([_, _, _, _, _, _, _, _, _], true) => Photo::default(),
                ([_, _, _, _, _, _, _, _, _, ev, hfov, clear], false)
                    if (-4.0..=4.).contains(ev)
                        && (35.0..=90.).contains(hfov)
                        && matches!(*clear, 0.0 | 1.0) =>
                {
                    Photo {
                        ev: *ev,
                        hfov: *hfov,
                        clear: *clear == 1.,
                    }
                }
                _ => return Err(invalid()),
            };
            let &[t, lat, lon, h, yaw, pitch, x, y, z, ..] = v.as_slice() else {
                return Err(invalid());
            };
            let sun = DVec3::new(x, y, z);
            if !v.iter().all(|x| x.is_finite())
                || t <= last
                || (i == 0 && t != 0.)
                || lat.abs() > FRAC_PI_2
                || pitch.abs() > FRAC_PI_2
                || !(1.7..=800000.).contains(&h)
                || (sun.length() - 1.).abs() > 1e-6
            {
                return Err(invalid());
            }
            samples.push((
                t,
                Pose {
                    site: Site { lat, lon, h },
                    photo,
                    yaw,
                    pitch,
                    sun,
                },
            ));
            last = t;
        }
        if samples.is_empty() {
            return Err("empty replay".into());
        }
        Ok(Self(samples))
    }
    pub fn duration(&self) -> f64 {
        self.0.last().unwrap().0
    }
    fn sample(&self, t: f64) -> Pose {
        let j = self.0.partition_point(|&(time, _)| time <= t);
        if j == 0 {
            return self.0[0].1;
        }
        let (start, a) = self.0[j - 1];
        if t == start {
            return a;
        }
        let Some(&(end, b)) = self.0.get(j) else {
            return a;
        };
        let u = (t - start) / (end - start);
        let lerp = |a: f64, b: f64| a + (b - a) * u;
        let angle = |a: f64, b: f64| a + u * (b - a).sin().atan2((b - a).cos());
        Pose {
            site: Site {
                lat: lerp(a.site.lat, b.site.lat),
                lon: angle(a.site.lon, b.site.lon),
                h: lerp(a.site.h, b.site.h),
            },
            photo: Photo {
                ev: lerp(a.photo.ev, b.photo.ev),
                hfov: lerp(a.photo.hfov, b.photo.hfov),
                clear: a.photo.clear,
            },
            yaw: angle(a.yaw, b.yaw),
            pitch: lerp(a.pitch, b.pitch),
            sun: a.sun.lerp(b.sun, u).try_normalize().unwrap_or(a.sun),
        }
    }
}

#[derive(Resource)]
pub struct Flight {
    pub pose: Pose,
    pub earth: Earth,
    pub time: f64,
    pub playing: bool,
    pub track: Option<Track>,
    pub walk_sun: Option<DVec3>,
    pub speed: f64,
    pub ground: f64,
    pub land: bool,
}
impl Flight {
    pub fn duration(&self) -> f64 {
        if self.walk_sun.is_some() {
            WALK_END
        } else {
            self.track.as_ref().map_or(END, Track::duration)
        }
    }
}

#[derive(Resource, Default)]
pub struct Input {
    pub dt: f64,
    pub movement: DVec3, // right, forward, up
    pub turn: f64,
    pub tilt: f64,
    pub solar: f64,
}

fn fly(mut flight: ResMut<Flight>, input: Res<Input>, mut surface: NonSendMut<Surface>) {
    let mut follow = flight.land || flight.pose.site.h - flight.ground <= 1.70001;
    flight.land = false;
    let mut on_route = false;
    let mut p = flight.pose;
    if input.movement != DVec3::ZERO || input.turn != 0. || input.tilt != 0. || input.solar != 0. {
        flight.playing = false;
        let dt = input.dt.min(0.1);
        p.yaw += input.turn * dt;
        p.pitch = (p.pitch + input.tilt * dt).clamp(-FRAC_PI_2, FRAC_PI_2);
        let [e, n, _] = p.site.enu();
        let (s, c) = p.yaw.sin_cos();
        let dir = input.movement;
        let agl = if follow {
            1.7
        } else {
            p.site.h - flight.ground
        };
        let step = flight.speed * (2. + agl.max(0.) * 0.35).min(50000.) * dt;
        if dir.x != 0. || dir.y != 0. {
            let xyz = p.site.ecef(flight.earth)
                + step * ((e * c - n * s) * dir.x + (n * c + e * s) * dir.y);
            let site = flight.earth.site(xyz);
            // Carry the horizontal heading through either pole, where the
            // geographic north basis reverses in a single step.
            let [east, north, up] = site.enu();
            let transport = bevy_math::DQuat::from_rotation_arc(p.site.enu()[2], up);
            let heading = transport * (n * c + e * s);
            p.yaw = heading.dot(east).atan2(heading.dot(north));
            p.site.lat = site.lat;
            p.site.lon = site.lon;
        }
        follow &= dir.z <= 0.;
        p.site.h = (p.site.h + step * dir.z).clamp(1.7, 800000.);
        p.sun = bevy_math::DQuat::from_rotation_z(dt * input.solar) * p.sun;
    } else if flight.playing {
        follow = false;
        on_route = flight.track.is_none() && flight.walk_sun.is_none();
        let end = flight.duration();
        flight.time = (flight.time + input.dt).min(end);
        if let Some(sun) = flight.walk_sun {
            p = rim_walk(flight.time, sun);
            follow = true;
        } else {
            p = flight.track.as_ref().map_or_else(
                || route(flight.time, flight.earth),
                |track| track.sample(flight.time),
            );
        }
        if flight.track.is_none() || flight.walk_sun.is_some() {
            p.photo = flight.pose.photo;
        }
        flight.playing = flight.time < end;
    }
    if flight.earth == WGS84 {
        surface.update(p);
        flight.ground = surface.ground;
        let hint = p.site.h;
        if on_route {
            place(&mut p, flight.ground, flight.time)
        }
        if follow {
            p.site.h = flight.ground + 1.7
        }
        p.site.h = p.site.h.max(flight.ground + 1.7);
        if p.site.h != hint {
            surface.reproject(p)
        }
    }
    flight.pose = p;
}

pub fn simulation(earth: Earth, track: Option<Track>, detail: Option<&std::path::Path>) -> App {
    let mut app = App::new();
    let mut surface = Surface::new(detail);
    if earth == WGS84 {
        surface.settle(track.as_ref().map_or_else(|| demo(0.), |t| t.sample(0.)));
    }
    app.insert_non_send_resource(surface);
    app.insert_resource(Flight {
        pose: route(0., earth),
        earth,
        time: 0.,
        playing: true,
        track,
        walk_sun: None,
        speed: 1.,
        ground: 0.,
        land: false,
    })
    .init_resource::<Input>()
    .add_systems(Update, fly);
    app.update();
    app
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_round_trip_and_dateline() {
        let mut data = Vec::new();
        writeln!(data, "{HEADER}").unwrap();
        let mut a = demo(0.);
        a.site.lon = 179_f64.to_radians();
        let mut b = demo(75.);
        b.site.lon = -a.site.lon;
        write_sample(&mut data, 0., a).unwrap();
        write_sample(&mut data, 2., b).unwrap();
        let csv = String::from_utf8(data).unwrap();
        let track = Track::parse(&csv).unwrap();
        assert_eq!(track.sample(0.).site.ecef(WGS84), a.site.ecef(WGS84));
        assert_eq!(track.sample(0.).sun, a.sun);
        assert!((track.sample(1.).site.lon.abs().to_degrees() - 180.).abs() < 1e-9);
        assert_eq!(track.sample(2.).site.ecef(WGS84), b.site.ecef(WGS84));
        assert!(Track::parse(&csv.replace("\n2,", "\n0,")).is_err());
        assert!(Track::parse(&csv.replace("400000", "NaN")).is_err());
    }

    #[test]
    fn manual_takeover_stops_clock_and_respects_surface() {
        let mut app = simulation(WGS84, None, Some(&crate::surface::detail_path()));
        *app.world_mut().resource_mut::<Input>() = Input {
            dt: 0.1,
            movement: DVec3::new(1., 0., -1.),
            turn: 1.,
            ..Default::default()
        };
        app.update();
        let f = app.world().resource::<Flight>();
        assert!(!f.playing);
        assert_eq!(f.time, 0.);
        assert!((f.pose.site.h - f.ground - 1.7).abs() < 1e-6);
        assert!(f.pose.site.lon > demo(0.).site.lon);
        assert!(f.pose.yaw > demo(0.).yaw);
    }

    #[test]
    fn cross_date_line_and_poles_without_reversing() {
        let mut app = simulation(WGS84, None, None);
        for (lat, lon, yaw) in [
            (89.999999_f64, 0_f64, 0_f64),
            (-89.999999, 0., 180.),
            (0., 179.999999, 90.),
        ] {
            let mut p = Pose::new(1.7, 0.);
            p.site.lat = lat.to_radians();
            p.site.lon = lon.to_radians();
            p.yaw = yaw.to_radians();
            let heading = p.camera()[2];
            let start = p.site.ecef(WGS84);
            let mut surface = app.world_mut().non_send_resource_mut::<Surface>();
            surface.settle(p);
            let floor = surface.ground;
            let mut f = app.world_mut().resource_mut::<Flight>();
            f.ground = floor;
            f.pose = p;
            f.pose.site.h += floor;
            *app.world_mut().resource_mut::<Input>() = Input {
                dt: 0.1,
                movement: DVec3::Y,
                ..Default::default()
            };
            for i in 1..=10 {
                app.update();
                let f = app.world().resource::<Flight>();
                assert!((f.pose.site.h - f.ground - 1.7).abs() < 1e-6);
                assert!(f.pose.camera()[2].dot(heading) > 0.99999);
                assert!((f.pose.site.ecef(WGS84) - start).dot(heading) > 0.24 * i as f64);
            }
        }
    }

    #[test]
    fn replay_below_terrain_is_lifted_to_the_rendered_surface() {
        let mut p = demo(0.);
        p.site.h = 1.7;
        let app = simulation(WGS84, Some(Track(vec![(0., p)])), None);
        let f = app.world().resource::<Flight>();
        assert!(f.ground > 1000.);
        assert_eq!(f.pose.site.h, f.ground + 1.7);
    }

    #[test]
    fn review_views() {
        let g1 = preset(WGS84, 1);
        assert!((g1.site.h - SUMMIT - 1.7).abs() < 1e-6);
        let nadir = preset(WGS84, 4);
        assert_eq!(nadir.site.h, 400000.);
        assert!(nadir.camera()[2].dot(nadir.site.enu()[2]) < -0.999999);
        assert_eq!(g1.sun, nadir.sun);
        let dusk = preset(WGS84, 5);
        assert_eq!(dusk.site.h, 400000.);
        assert!(dusk.sun.dot(dusk.site.enu()[2]) < 0.);
        assert_eq!(route(0., SPHERE).site.h, 1.7);
    }

    #[test]
    fn ground_presets_and_rim_crossing() {
        let g1 = preset(WGS84, 1);
        let g2 = preset(WGS84, 7);
        let crossing = rim_walk(68. / 196. * WALK_END, g2.sun);
        for p in [g2, crossing] {
            assert!(p.site.ecef(WGS84).distance(g1.site.ecef(WGS84)) < 1e-6);
            assert!(p.camera()[2].distance(g1.camera()[2]) < 1e-9);
            let [e, n, u] = p.site.enu();
            assert!((p.sun.dot(u).asin().to_degrees() - 9.).abs() < 1e-8);
            assert!((p.sun.dot(e).atan2(p.sun.dot(n)).to_degrees() - 115.).abs() < 1e-8);
        }
        assert!(g1.sun.dot(g1.site.enu()[2]) > 0.8);
    }

    #[test]
    fn low_sun_walk_holds_agl_and_allows_takeover() {
        let mut app = simulation(WGS84, None, Some(&crate::surface::detail_path()));
        let sun = preset(WGS84, 7).sun;
        app.world_mut().resource_mut::<Flight>().walk_sun = Some(sun);
        app.world_mut().resource_mut::<Input>().dt = 0.25;
        for i in 1..=560 {
            app.update();
            let f = app.world().resource::<Flight>();
            assert_eq!(f.pose.sun, sun);
            assert_eq!(f.playing, i != 560);
            assert_eq!(f.pose.site.h, f.ground + 1.7);
            if i == 80 {
                app.world_mut().resource_mut::<Input>().movement = DVec3::X;
                app.update();
                let mut f = app.world_mut().resource_mut::<Flight>();
                assert!(!f.playing);
                assert_eq!(f.time, 20.);
                assert_eq!(f.pose.site.h, f.ground + 1.7);
                f.playing = true;
                app.world_mut().resource_mut::<Input>().movement = DVec3::ZERO;
            }
        }
    }

    #[test]
    fn photo_settings_and_legacy_replays() {
        let a = demo(0.);
        let mut b = demo(35.);
        b.photo = Photo {
            ev: -2.,
            hfov: 90.,
            clear: true,
        };
        let mut data = Vec::new();
        writeln!(data, "{HEADER}").unwrap();
        write_sample(&mut data, 0., a).unwrap();
        write_sample(&mut data, 1., b).unwrap();
        let csv = String::from_utf8(data).unwrap();
        let track = Track::parse(&csv).unwrap();
        assert_eq!(
            track.sample(0.5).photo,
            Photo {
                ev: -1.,
                hfov: 75.,
                clear: false
            }
        );
        assert_eq!(track.sample(1.).photo, b.photo);
        for bad in [",5,90,1", ",-2,10,1", ",-2,90,2"] {
            assert!(Track::parse(&csv.replace(",-2,90,1", bad)).is_err());
        }
        let legacy = csv
            .lines()
            .map(|l| l.split(',').take(9).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            Track::parse(&legacy).unwrap().sample(1.).photo,
            Photo::default()
        );
    }

    #[test]
    fn horizon_tours() {
        let sunset = Track::tour("sunset").unwrap();
        assert!(sunset.sample(6.).sun.distance(preset(WGS84, 5).sun) < 1e-9);
        let scan = Track::tour("scan").unwrap();
        assert_eq!(scan.sample(0.).site.h, 200000.);
        assert_eq!(scan.sample(scan.duration()).site.h, 800000.);
        for (t, p) in scan.0 {
            assert!((p.pitch.cos() * (R + p.site.h) - R).abs() < 1e-6, "{t}");
        }
    }

    #[test]
    fn timeline() {
        for (t, h) in [
            (0., SUMMIT + 1.7),
            (35., 10000.),
            (42., 30000.),
            (48., 100000.),
            (55., 400000.),
            (75., 400000.),
            (115., SUMMIT + 1.7),
        ] {
            assert_eq!(demo(t).site.h, h);
        }
        let mut app = simulation(WGS84, None, Some(&crate::surface::detail_path()));
        let start = app.world().resource::<Flight>().pose;
        for _ in 0..3 {
            let mut f = app.world_mut().resource_mut::<Flight>();
            f.playing = true;
            f.time = 0.;
            let mut previous = start.site.h;
            for i in 1..=1200 {
                app.world_mut().resource_mut::<Input>().dt = 0.1;
                app.update();
                let p = app.world().resource::<Flight>().pose;
                assert!(p.site.h >= 1.7 && p.site.h <= 400000.);
                assert!(p.sun == demo(0.).sun);
                assert!(p.site.h >= app.world().resource::<Flight>().ground + 1.7 - 1e-6);
                if (151..=550).contains(&i) {
                    assert!(
                        p.site.h >= previous - 1e-6,
                        "step {i} {previous} -> {}",
                        p.site.h
                    )
                }
                previous = p.site.h;
            }
            assert!(
                app.world()
                    .resource::<Flight>()
                    .pose
                    .site
                    .ecef(WGS84)
                    .distance(start.site.ecef(WGS84))
                    < 0.1
            );
        }
    }
}
