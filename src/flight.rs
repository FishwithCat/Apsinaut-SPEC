use crate::navigation::{EYE_HEIGHT, Target, drag};
use crate::{bodies::*, geo::*, planet::BodyDefinition, surface::Surface};
use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_math::{DVec2, DVec3};
use std::{
    f64::consts::FRAC_PI_2,
    io::{self, Write},
};

pub use crate::routes::*;
mod replay;
use crate::{
    clock::Clock,
    planet::{BodyState, Frame, Lighting},
};
use replay::Sample;
pub use replay::{HEADER, Track, write_moving, write_sample};

#[derive(Resource)]
pub struct Flight {
    pub pose: Pose,
    pub body: BodyDefinition,
    detail: Option<std::path::PathBuf>,
    pub time: f64,
    pub clock: Clock,
    pub state: BodyState,
    pub cut: u64,
    track_cut: Option<u64>,
    clock_residual: f64,
    time_residual: f64,
    pub playing: bool,
    pub track: Option<Track>,
    pub walk_sun: Option<DVec3>,
    pub speed: f64,
    pub ground: f64,
    pub land: bool,
    pub target: Option<Target>,
}
impl Flight {
    pub fn write(&self, out: &mut impl Write, t: f64) -> io::Result<()> {
        let mut clock = self.clock;
        clock.paused |= self.replay_held();
        Sample {
            t,
            pose: self.pose,
            body: self.body,
            clock,
            cut: self.cut,
        }
        .write(out)
    }

    pub fn replay_held(&self) -> bool {
        !self.playing && self.track_cut.is_some()
    }

    pub fn take_over(&mut self) {
        self.playing = false;
        self.track_cut = None;
    }

    pub fn toggle_clock(&mut self) {
        let resume = self.clock.paused || self.replay_held();
        if self.track.is_some() {
            self.take_over();
        }
        self.clock.paused = !resume;
        if resume && self.clock.lighting == Lighting::Manual {
            self.clock.lighting = Lighting::Relative {
                epoch: self.clock.seconds,
                sun: self.pose.sun,
            };
        }
    }

    pub fn set_date(&mut self, seconds: f64) {
        self.take_over();
        self.clock.seconds = seconds;
        self.clock.lighting = Lighting::Date;
        self.clock_residual = 0.;
        self.cut += 1;
    }

    pub fn toggle_frame(&mut self) {
        self.take_over();
        self.target = None;
        self.clock.frame = match self.clock.frame {
            Frame::Body => Frame::Space,
            Frame::Space => Frame::Body,
        };
    }

    pub fn seek(&mut self, seconds: f64) {
        self.time = seconds.clamp(0., self.duration());
        self.time_residual = 0.;
        self.playing = true;
        self.track_cut = None;
        self.clock.frame = Frame::Body;
        self.cut += 1;
    }

    pub fn toggle_playback(&mut self) {
        if !self.playing && self.track_cut.is_none() {
            self.seek(self.time);
        } else {
            self.playing = !self.playing;
        }
    }

    pub fn switch(&mut self, body: BodyDefinition) {
        self.target = None;
        self.body = body;
        self.track = None;
        self.walk_sun = None;
        self.seek(0.);
        self.clock = Clock::default();
        self.clock_residual = 0.;
        self.pose = route(0., body);
        self.land = true;
        self.ground = 0.;
    }

    pub fn level_view(&mut self) {
        self.take_over();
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
        self.take_over();
        self.target = None;
        self.land = false;
        self.pose.pitch = -FRAC_PI_2;
        self.pose.site.h = height.unwrap_or_else(|| {
            self.body
                .overview_height(self.pose.photo.hfov, WIDTH as f64 / HEIGHT as f64)
        });
    }

    pub fn lock(&mut self, site: Site, descend: bool) {
        self.take_over();
        self.land = false;
        self.clock.frame = Frame::Body;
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
        self.take_over();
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
        self.take_over();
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
        flight.take_over();
        flight.clock.lighting = Lighting::Manual;
        p.sun = bevy_math::DQuat::from_rotation_z(dt * input.solar) * p.sun;
    }
    if manual {
        flight.take_over();
    }
    let replay = flight.playing && flight.track.is_some() && flight.walk_sun.is_none();
    if !replay && !flight.replay_held() {
        let f = &mut *flight;
        f.clock.advance(input.dt, &mut f.clock_residual);
    }
    let previous_ground = flight.ground;
    if let Some(target) = &mut flight.target {
        target.step(&mut p, dt, previous_ground, body);
        follow = false;
    } else if manual {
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
        let step = input.dt - flight.time_residual;
        let next = flight.time + step;
        flight.time_residual = (next - flight.time) - step;
        flight.time = next.min(end);
        if let Some(sun) = flight.walk_sun {
            p = rim_walk(flight.time, sun);
            follow = true;
        } else if let Some(track) = &flight.track {
            let sample = track.at(flight.time);
            if flight.track_cut != Some(sample.cut) || sample.body != flight.body {
                flight.cut += 1;
            }
            flight.track_cut = Some(sample.cut);
            flight.body = sample.body;
            flight.clock = sample.clock;
            flight.clock_residual = 0.;
            p = sample.pose;
        } else {
            p = route(flight.time, flight.body);
        }
        if flight.track.is_none() || flight.walk_sun.is_some() {
            p.photo = flight.pose.photo;
        }
        flight.playing = flight.time < end;
    }
    // Resolve once, before picking, LOD, CPU shadow selection and GPU upload.
    let state = flight
        .body
        .state(flight.clock.seconds, flight.clock.lighting, p.sun);
    if !replay && flight.clock.frame == Frame::Space {
        state.hold_in_space(flight.state, &mut p);
    }
    p.sun = state.sun;
    flight.state = state;
    if flight.body != surface.body {
        let mut next = Surface::new(flight.body, flight.detail.as_deref());
        if flight.track.is_some() && !crate::earth::options().interactive {
            next.settle(p);
        }
        *surface = next;
    }
    if !flight.body.analytic() {
        surface.target = flight.target.as_ref().map(|t| t.site);
        surface.select_cut(p);
        flight.ground = surface.ground;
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
        surface.reproject(p);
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
        clock: Clock::default(),
        state: body.state(0., Lighting::Manual, route(0., body).sun),
        cut: 0,
        track_cut: None,
        time_residual: 0.,
        clock_residual: 0.,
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
        let app = simulation(EARTH, Some(Track(vec![Sample::fixed(0., p, EARTH)])), None);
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
        for Sample { t, pose: p, .. } in scan.0 {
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
        let old = format!("{}\n0,0,0,2,0,0,1,0,0,0,60,0", replay::PHOTO_HEADER);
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

#[cfg(test)]
mod time_tests;
