use crate::navigation::{EYE_HEIGHT, Target, drag};
use crate::{bodies::*, geo::*, planet::BodyDefinition, surface::Surface};
use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_math::{DVec2, DVec3};
use std::{
    f64::consts::FRAC_PI_2,
    fs,
    io::{self, Write},
};

pub use crate::routes::*;
const LEGACY: &str =
    "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z";
const PHOTO_HEADER: &str = "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z,ev,hfov_deg,clear";
pub const HEADER: &str = "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z,ev,hfov_deg,clear,body,version";
pub fn write_sample(out: &mut impl Write, t: f64, p: Pose, body: BodyDefinition) -> io::Result<()> {
    let Site { lat, lon, h } = p.site;
    writeln!(
        out,
        "{t},{lat},{lon},{h},{},{},{},{},{},{},{},{},{},{}",
        p.yaw,
        p.pitch,
        p.sun.x,
        p.sun.y,
        p.sun.z,
        p.photo.ev,
        p.photo.hfov,
        p.photo.clear as u8,
        body.name(),
        body.layer.version
    )
}

pub struct Track(Vec<(f64, Pose, BodyDefinition)>);
impl Track {
    pub fn load(path: &str, catalog: &Catalog) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        Self::parse(&text, catalog)
    }

    pub fn tour(name: &str, body: BodyDefinition) -> Result<Self, String> {
        let duration = match name {
            "sunset" => 12,
            "scan" => 20,
            _ => return Err(format!("unknown tour {name}")),
        };
        let mut samples = Vec::new();
        for i in 0..=duration * 30 {
            let t = i as f64 / 30.;
            let u = smooth(t / duration as f64);
            let mut p = preset(body, 5);
            if name == "sunset" {
                let up = p.site.enu()[2];
                let horizontal = (p.sun - up * up.dot(p.sun)).normalize();
                let (s, c) = (p.pitch + (2.34 - 4. * u).to_radians()).sin_cos();
                p.sun = horizontal * c + up * s;
            } else {
                p = preset(body, 6);
                p.site.h = 200_000. + 600_000. * u;
                let r = body
                    .environment
                    .atmosphere
                    .map_or(body.shape.a, |atm| atm.radius * 1000.);
                p.pitch = -(r / (r + p.site.h)).acos();
                p.yaw = (u - 0.5) * 1.4;
            }
            samples.push((t, p, body));
        }
        Ok(Self(samples))
    }

    fn parse(text: &str, catalog: &Catalog) -> Result<Self, String> {
        let mut lines = text.lines();
        let (legacy, tagged) = match lines.next() {
            Some(LEGACY) => (true, false),
            Some(PHOTO_HEADER) => (false, false),
            Some(HEADER) => (false, true),
            _ => return Err("incorrect replay header".into()),
        };
        let mut samples = vec![];
        let mut last = -1.;
        for (i, line) in lines.enumerate() {
            let invalid = || format!("bad sample at line {}", i + 2);
            let (line, body) = if tagged {
                let (line, version) = line.rsplit_once(',').ok_or_else(invalid)?;
                let (line, name) = line.rsplit_once(',').ok_or_else(invalid)?;
                let body = if name == CHECK.name() {
                    CHECK
                } else {
                    catalog.get(name)?
                };
                let version = version.parse::<u32>().map_err(|_| invalid())?;
                if version != body.layer.version && !(body == EARTH && version == 20261218) {
                    return Err(format!(
                        "dataset version mismatch for {name} at line {}",
                        i + 2
                    ));
                }
                (line, body)
            } else {
                (line, catalog.get(EARTH.name())?)
            };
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
                || !(body.min_height + EYE_HEIGHT..=body.ceiling()).contains(&h)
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
                body,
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
    pub fn body(&self, t: f64) -> BodyDefinition {
        self.0[self.0.partition_point(|x| x.0 <= t).saturating_sub(1)].2
    }
    pub(crate) fn sample(&self, t: f64) -> Pose {
        let j = self.0.partition_point(|x| x.0 <= t);
        if j == 0 {
            return self.0[0].1;
        }
        let (start, a, body) = self.0[j - 1];
        if t == start {
            return a;
        }
        let Some(&(end, b, next)) = self.0.get(j) else {
            return a;
        };
        if next != body {
            return a;
        }
        let u = (t - start) / (end - start);
        let lerp = |a: f64, b: f64| a + (b - a) * u;
        let angle = |a: f64, b: f64| a + u * (b - a).sin().atan2((b - a).cos());
        let (site, yaw) = if a.site.lat.abs() > 80_f64.to_radians()
            && a.site.lat * b.site.lat > 0.
            && b.site.lat.abs() > 80_f64.to_radians()
        {
            // Longitude and yaw are individually singular at a pole.
            // Interpolate both headings in the same transported basis.
            let site = a.site.along_arc(b.site, u);
            let mut left = a;
            let mut right = b;
            left.move_to(site);
            right.move_to(site);
            (site, angle(left.yaw, right.yaw))
        } else {
            (
                Site {
                    lat: lerp(a.site.lat, b.site.lat),
                    lon: angle(a.site.lon, b.site.lon),
                    h: lerp(a.site.h, b.site.h),
                },
                angle(a.yaw, b.yaw),
            )
        };
        Pose {
            site,
            photo: Photo {
                ev: lerp(a.photo.ev, b.photo.ev),
                hfov: lerp(a.photo.hfov, b.photo.hfov),
                clear: a.photo.clear,
            },
            yaw,
            pitch: lerp(a.pitch, b.pitch),
            sun: a.sun.lerp(b.sun, u).try_normalize().unwrap_or(a.sun),
        }
    }
}

#[derive(Resource)]
pub struct Flight {
    pub pose: Pose,
    pub body: BodyDefinition,
    detail: Option<std::path::PathBuf>,
    pub time: f64,
    pub playing: bool,
    pub track: Option<Track>,
    pub walk_sun: Option<DVec3>,
    pub speed: f64,
    pub ground: f64,
    pub land: bool,
    pub target: Option<Target>,
}
impl Flight {
    pub fn switch(&mut self, body: BodyDefinition) {
        self.target = None;
        self.body = body;
        self.track = None;
        self.walk_sun = None;
        self.playing = true;
        self.time = 0.;
        self.pose = route(0., body);
        self.land = true;
        self.ground = 0.;
    }

    pub fn level_view(&mut self) {
        self.playing = false;
        self.target = None;
        self.pose.pitch = 0.;
    }

    pub fn globe(&mut self) {
        self.pose.photo.hfov = HFOV;
        self.pose.yaw = 0.;
        self.pose.sun = self.pose.site.enu()[2];
        let height = (self.body == EARTH).then_some(36e6);
        self.overview(height);
    }

    pub fn overview(&mut self, height: Option<f64>) {
        self.playing = false;
        self.target = None;
        self.land = false;
        self.pose.pitch = -FRAC_PI_2;
        self.pose.site.h = height.unwrap_or_else(|| {
            self.body
                .overview_height(self.pose.photo.hfov, WIDTH as f64 / HEIGHT as f64)
        });
    }

    pub fn lock(&mut self, site: Site, descend: bool) {
        self.playing = false;
        self.land = false;
        self.target = Some(Target::new(
            self.body,
            self.pose,
            site,
            self.ground,
            descend,
        ));
    }

    pub fn jump(&mut self, site: Site) {
        self.pose.move_to(Site {
            h: 400_000.,
            ..site
        });
        self.pose.pitch = -FRAC_PI_2;
        self.lock(site, true);
    }

    pub fn zoom(&mut self, steps: f64) {
        self.playing = false;
        self.land = false;
        let factor = (-steps * 0.22).exp();
        if let Some(target) = &mut self.target {
            target.zoom(factor);
        } else {
            let agl = (self.pose.site.h - self.ground).max(EYE_HEIGHT);
            self.pose.site.h =
                (self.ground + (agl * factor).max(EYE_HEIGHT)).min(self.body.ceiling());
        }
    }

    pub fn drag(&mut self, from: DVec2, to: DVec2) {
        self.playing = false;
        self.target = None;
        let agl = (self.pose.site.h - self.ground).max(EYE_HEIGHT);
        drag(&mut self.pose, self.body.shape, from, to, agl);
    }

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
    let mut follow = flight.land || flight.pose.site.h - flight.ground <= EYE_HEIGHT + 1e-5;
    flight.land = false;
    let mut on_route = false;
    let mut p = flight.pose;
    let manual = input.movement != DVec3::ZERO || input.turn != 0. || input.tilt != 0.;
    if manual || flight.playing {
        flight.target = None;
    }
    let body = flight.body;
    let dt = input.dt.min(0.1);
    if input.solar != 0. {
        flight.playing = false;
        p.sun = bevy_math::DQuat::from_rotation_z(dt * input.solar) * p.sun;
    }
    let previous_ground = flight.ground;
    if let Some(target) = &mut flight.target {
        target.step(&mut p, dt, previous_ground, body);
        follow = false;
    } else if manual {
        flight.playing = false;

        p.yaw += input.turn * dt;
        p.pitch = (p.pitch + input.tilt * dt).clamp(-FRAC_PI_2, FRAC_PI_2);
        let [e, n, _] = p.site.enu();
        let (s, c) = p.yaw.sin_cos();
        let dir = input.movement;
        let agl = if follow {
            EYE_HEIGHT
        } else {
            p.site.h - flight.ground
        };
        let step = flight.speed * (2. + agl.max(0.) * 0.35) * dt;
        if dir.x != 0. || dir.y != 0. {
            let xyz = p.site.ecef(flight.body.shape)
                + step * ((e * c - n * s) * dir.x + (n * c + e * s) * dir.y);
            let site = flight.body.shape.site(xyz);
            p.move_to(Site {
                h: p.site.h,
                ..site
            });
        }
        follow &= dir.z <= 0.;
        p.site.h = (p.site.h + step * dir.z).clamp(body.min_height + EYE_HEIGHT, body.ceiling());
    } else if flight.playing {
        follow = false;
        on_route = flight.track.is_none() && flight.walk_sun.is_none();
        let end = flight.duration();
        flight.time = (flight.time + input.dt).min(end);
        if let Some(sun) = flight.walk_sun {
            p = rim_walk(flight.time, sun);
            follow = true;
        } else {
            if let Some(track) = &flight.track {
                flight.body = track.body(flight.time);
            }
            p = flight.track.as_ref().map_or_else(
                || route(flight.time, flight.body),
                |track| track.sample(flight.time),
            );
        }
        if flight.track.is_none() || flight.walk_sun.is_some() {
            p.photo = flight.pose.photo;
        }
        flight.playing = flight.time < end;
    }
    if flight.body != surface.body {
        let mut next = Surface::new(flight.body, flight.detail.as_deref());
        if flight.track.is_some() && !crate::earth::options().interactive {
            next.settle(p);
        }
        *surface = next;
    }
    if !flight.body.analytic() {
        surface.target = flight.target.as_ref().map(|t| t.site);
        surface.update(p);
        flight.ground = surface.ground;
        let hint = p.site.h;
        if on_route {
            place(&mut p, flight.ground, flight.time)
        }
        let floor = flight.ground + EYE_HEIGHT;
        p.site.h = if follow {
            floor
        } else if let Some(target) = &flight.target {
            target.height(flight.ground, body.ceiling())
        } else {
            p.site.h.max(floor)
        };
        if p.site.h != hint {
            surface.reproject(p)
        }
    } else {
        flight.ground = 0.;
    }
    flight.pose = p;
}

pub fn simulation(
    body: BodyDefinition,
    track: Option<Track>,
    detail: Option<&std::path::Path>,
) -> App {
    let mut app = App::new();
    let mut surface = Surface::new(body, detail);
    let settings = crate::earth::options();
    if !body.analytic() {
        let pose = track
            .as_ref()
            .map_or_else(|| route(0., body), |t| t.sample(0.));
        if settings.warm_start {
            surface.settle_for(pose, std::time::Duration::from_millis(120));
        } else if !settings.interactive {
            surface.settle(pose);
        }
    }
    app.insert_non_send_resource(surface);
    app.insert_resource(Flight {
        pose: route(0., body),
        body,
        detail: detail.map(ToOwned::to_owned),
        time: 0.,
        playing: true,
        track,
        walk_sun: None,
        speed: 1.,
        ground: 0.,
        land: false,
        target: None,
    })
    .init_resource::<Input>()
    .add_systems(Update, fly);
    app.update();
    app
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "earth-data")]
    fn parse(s: &str) -> Result<Track, String> {
        Track::parse(s, &Catalog::default())
    }
    #[cfg(feature = "earth-data")]
    #[test]
    fn recording_round_trip_and_dateline() {
        let mut data = Vec::new();
        writeln!(data, "{HEADER}").unwrap();
        let mut a = demo(0.);
        a.site.lon = 179_f64.to_radians();
        let mut b = demo(75.);
        b.site.lon = -a.site.lon;
        write_sample(&mut data, 0., a, EARTH).unwrap();
        write_sample(&mut data, 2., b, EARTH).unwrap();
        let csv = String::from_utf8(data).unwrap();
        let track = parse(&csv).unwrap();
        assert_eq!(track.sample(0.).site.ecef(WGS84), a.site.ecef(WGS84));
        assert_eq!(track.sample(0.).sun, a.sun);
        assert!((track.sample(1.).site.lon.abs().to_degrees() - 180.).abs() < 1e-9);
        assert_eq!(track.sample(2.).site.ecef(WGS84), b.site.ecef(WGS84));
        assert!(parse(&csv.replace("\n2,", "\n0,")).is_err());
        assert!(parse(&csv.replace("400000", "NaN")).is_err());
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn manual_takeover_stops_clock_and_respects_surface() {
        let mut app = simulation(EARTH, None, Some(&crate::bodies::detail_path()));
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

    #[cfg(feature = "earth-data")]
    #[test]
    fn cross_date_line_and_poles_without_reversing() {
        let mut app = simulation(EARTH, None, None);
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

    #[cfg(feature = "earth-data")]
    #[test]
    fn replay_below_terrain_is_lifted_to_the_rendered_surface() {
        let mut p = demo(0.);
        p.site.h = 1.7;
        let app = simulation(EARTH, Some(Track(vec![(0., p, EARTH)])), None);
        let f = app.world().resource::<Flight>();
        assert!(f.ground > 1000.);
        assert_eq!(f.pose.site.h, f.ground + 1.7);
    }

    #[test]
    fn review_views() {
        let g1 = preset(EARTH, 1);
        assert!((g1.site.h - SUMMIT - 1.7).abs() < 1e-6);
        let nadir = preset(EARTH, 4);
        assert_eq!(nadir.site.h, 400000.);
        assert!(nadir.camera()[2].dot(nadir.site.enu()[2]) < -0.999999);
        assert_eq!(g1.sun, nadir.sun);
        let dusk = preset(EARTH, 5);
        assert_eq!(dusk.site.h, 400000.);
        assert!(dusk.sun.dot(dusk.site.enu()[2]) < 0.);
        assert_eq!(route(0., CHECK).site.h, 1.7);
    }

    #[test]
    fn ground_presets_and_rim_crossing() {
        let g1 = preset(EARTH, 1);
        let g2 = preset(EARTH, 7);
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

    #[cfg(feature = "earth-data")]
    #[test]
    fn low_sun_walk_holds_agl_and_allows_takeover() {
        let mut app = simulation(EARTH, None, Some(&crate::bodies::detail_path()));
        let sun = preset(EARTH, 7).sun;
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

    #[cfg(feature = "earth-data")]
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
        write_sample(&mut data, 0., a, EARTH).unwrap();
        write_sample(&mut data, 1., b, EARTH).unwrap();
        let csv = String::from_utf8(data).unwrap();
        let track = parse(&csv).unwrap();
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
            assert!(parse(&csv.replace(",-2,90,1", bad)).is_err());
        }
        let legacy = csv
            .lines()
            .map(|l| l.split(',').take(9).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse(&legacy).unwrap().sample(1.).photo, Photo::default());
    }

    #[test]
    fn horizon_tours() {
        let sunset = Track::tour("sunset", EARTH).unwrap();
        assert!(sunset.sample(6.).sun.distance(preset(EARTH, 5).sun) < 1e-9);
        let scan = Track::tour("scan", EARTH).unwrap();
        assert_eq!(scan.sample(0.).site.h, 200000.);
        assert_eq!(scan.sample(scan.duration()).site.h, 800000.);
        for (t, p, _) in scan.0 {
            assert!((p.pitch.cos() * (R + p.site.h) - R).abs() < 1e-6, "{t}");
        }
    }

    #[cfg(feature = "earth-data")]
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
        let mut app = simulation(EARTH, None, Some(&crate::bodies::detail_path()));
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

    #[cfg(feature = "earth-data")]
    #[test]
    fn replay_versions_and_hard_body_cuts() {
        let mut csv = Vec::new();
        writeln!(csv, "{HEADER}").unwrap();
        let mut dry = route(0., DRY);
        dry.site = landing(DRY);
        dry.site.h = -1448.3;
        write_sample(&mut csv, 0., demo(55.), EARTH).unwrap();
        write_sample(&mut csv, 1., dry, DRY).unwrap();
        write_sample(&mut csv, 2., demo(55.), EARTH).unwrap();
        let text = String::from_utf8(csv).unwrap();
        assert!(parse(&text.replace("dry-test,1", "dry-test,2")).is_err());
        assert!(parse(&text.replace("dry-test", "missing")).is_err());
        assert!(parse(&text.replace("earth,2026121801", "earth,20261218")).is_ok());
        assert!(parse(&text.replace("earth,2026121801", "earth,111")).is_err());
        let track = parse(&text).unwrap();
        assert_eq!(track.sample(0.9), demo(55.));
        assert_eq!(track.sample(1.9), dry);
        let mut app = simulation(EARTH, Some(track), None);
        app.world_mut().resource_mut::<Input>().dt = 1.;
        app.update();
        let f = app.world().resource::<Flight>();
        assert_eq!(f.body, DRY);
        assert!((f.pose.site.h + 1448.3).abs() < 0.001);
        app.update();
        assert_eq!(app.world().resource::<Flight>().body, EARTH);
        let old = format!("{PHOTO_HEADER}\n0,0,0,2,0,0,1,0,0,0,60,0");
        assert_eq!(parse(&old).unwrap().body(0.), EARTH);
    }

    #[test]
    fn dry_flight_and_manual_descent_keep_signed_ground() {
        let mut app = simulation(DRY, None, None);
        let initial = app.world().resource::<Flight>().pose;
        assert!(initial.site.h < -1400.);
        for i in 1..=1200 {
            app.world_mut().resource_mut::<Input>().dt = 0.1;
            app.update();
            let f = app.world().resource::<Flight>();
            assert!(f.pose.site.h - f.ground >= 1.7 - 1e-6);
            if i == 600 {
                assert_eq!(f.pose.site.h, 400000.);
            }
        }
        let end = app.world().resource::<Flight>().pose;
        assert!(
            end.site
                .ecef(DRY.shape)
                .distance(initial.site.ecef(DRY.shape))
                < 0.1
        );
        for dir in [1., -1.] {
            app.world_mut().resource_mut::<Input>().movement = DVec3::Z * dir;
            app.update();
            let f = app.world().resource::<Flight>();
            assert!(f.pose.site.h < 0.);
            if dir > 0. {
                assert!(f.pose.site.h > initial.site.h)
            } else {
                assert!((f.pose.site.h - f.ground - 1.7).abs() < 1e-6)
            }
        }
    }

    #[test]
    fn matched_track_closes_on_same_view() {
        for t in [0., 4., 8., 12., 16., 20., 24., 28., COMPARE_END] {
            let (a, h) = compare(t, EARTH);
            let (b, k) = compare(t, DRY);
            assert_eq!((a.yaw, a.pitch, h), (b.yaw, b.pitch, k));
            assert!((1.7..=400000.).contains(&h));
        }
        for body in [DRY, EARTH] {
            assert_eq!(compare(0., body), compare(COMPARE_END, body));
        }
    }
}

#[test]
fn replay_polar_arc_and_ceiling() {
    let mut a = route(0., DRY);
    a.site = Site {
        lat: 89.9_f64.to_radians(),
        lon: 0.,
        h: 50e6,
    };
    a.yaw = 0.;
    a.pitch = -FRAC_PI_2;
    let mut b = a;
    b.site.lon = std::f64::consts::PI;
    b.yaw = std::f64::consts::PI;
    let mut csv = Vec::new();
    writeln!(csv, "{HEADER}").unwrap();
    write_sample(&mut csv, 0., a, DRY).unwrap();
    write_sample(&mut csv, 1., b, DRY).unwrap();
    let csv = String::from_utf8(csv).unwrap();
    let track = Track::parse(&csv, &Catalog::default()).unwrap();
    assert!(Track::parse(&csv.replace("50000000", "50000001"), &Catalog::default()).is_err());
    assert!((track.sample(0.5).site.lat - FRAC_PI_2).abs() < 1e-8);
    for i in 0..100 {
        let p = track.sample(i as f64 / 100.);
        assert_eq!(p.site.h, 50e6);
        assert!(p.camera()[1].dot(a.camera()[1]) > 0.999);
    }
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn manual_and_recorded_globe_limits() {
    let mut app = simulation(EARTH, None, None);
    app.world_mut().resource_mut::<Flight>().globe();
    *app.world_mut().resource_mut::<Input>() = Input {
        movement: DVec3::Z,
        dt: 0.1,
        ..Default::default()
    };
    let mut csv = Vec::new();
    writeln!(csv, "{HEADER}").unwrap();
    for i in 0..20 {
        let f = app.world().resource::<Flight>();
        write_sample(&mut csv, i as f64 / 10., f.pose, EARTH).unwrap();
        app.update();
    }
    let replay = Track::parse(&String::from_utf8(csv).unwrap(), &Catalog::default()).unwrap();
    assert_eq!(replay.sample(0.).site.h, 36e6);
    assert_eq!(replay.sample(1.9).site.h, 50e6);
    let mut f = app.world_mut().resource_mut::<Flight>();
    f.zoom(2.);
    assert!(f.pose.site.h < 50e6);
    f.zoom(-10.);
    assert_eq!(f.pose.site.h, 50e6);
}
