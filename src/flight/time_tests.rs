use super::*;

fn tick(app: &mut App, seconds: f64) {
    app.world_mut().resource_mut::<Input>().dt = seconds;
    app.update();
}

#[cfg(feature = "earth-data")]
#[test]
fn starting_default_clock_cycles_sunlight_without_stopping_route() {
    let mut app = simulation(EARTH, None, None);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert_eq!(f.clock, Clock::default());
    let initial = (f.pose, f.state, f.clock.seconds, f.cut);
    f.clock.rate = 7200.;
    f.toggle_clock();
    tick(&mut app, 0.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert!(f.playing);
    assert_eq!((f.pose, f.state, f.clock.seconds, f.cut), initial);
    let up = f.pose.site.enu()[2];
    assert!(f.pose.sun.dot(up) > 0.);
    f.toggle_playback();
    tick(&mut app, 6.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert_eq!(f.clock.seconds, 43200.);
    assert!(f.pose.sun.dot(up) < 0.);
    assert_eq!(f.pose.sun, f.state.sun);
    f.toggle_clock();
    let frozen = (f.clock, f.state, f.cut);
    tick(&mut app, 6.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert_eq!((f.clock, f.state, f.cut), frozen);
    f.toggle_clock();
    tick(&mut app, 6.);
    let f = app.world().resource::<Flight>();
    assert_eq!(f.clock.seconds, crate::clock::DAY);
    assert_eq!(f.cut, frozen.2);
    assert!(f.pose.sun.dot(up) > 0.);
}

#[test]
fn manual_sun_continues_from_current_time_and_replays_full_turn() {
    let mut app = simulation(DRY, None, None);
    let mut f = app.world_mut().resource_mut::<Flight>();
    f.globe();
    f.clock.seconds = 12345.;
    f.clock.rate = 10800.;
    tick(&mut app, 0.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    let start = f.pose.sun;
    f.toggle_clock();
    tick(&mut app, 0.);
    let f = app.world().resource::<Flight>();
    assert_eq!(f.pose.sun, start);
    assert_eq!(f.clock.seconds, 12345.);
    let mut csv = Vec::new();
    writeln!(csv, "{HEADER}").unwrap();
    f.write(&mut csv, 0.).unwrap();
    tick(&mut app, 1.);
    let quarter = app.world().resource::<Flight>().pose.sun;
    assert!(quarter.distance(bevy_math::DQuat::from_rotation_z(FRAC_PI_2) * start) < 1e-12);
    tick(&mut app, 3.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert!(f.pose.sun.distance(start) < 1e-12);
    f.write(&mut csv, 4.).unwrap();
    let track = Track::parse(std::str::from_utf8(&csv).unwrap(), &Catalog::default()).unwrap();
    assert_eq!(track.sample(1.).sun, quarter);
    f.set_date(12345.);
    tick(&mut app, 0.);
    let f = app.world().resource::<Flight>();
    assert_eq!(f.state, DRY.state(12345., Lighting::Date, start));
}

#[test]
fn starting_clock_takes_over_a_held_replay() {
    let mut app = simulation(DRY, Some(Track::tour("day", DRY).unwrap()), None);
    tick(&mut app, 1.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    f.toggle_playback();
    assert!(f.replay_held());
    let clock = f.clock;
    f.toggle_clock();
    tick(&mut app, 1.);
    let f = app.world().resource::<Flight>();
    assert!(!f.playing && !f.replay_held());
    assert_eq!(f.time, 1.);
    assert_eq!(f.clock.seconds, clock.seconds + clock.rate);
}

#[test]
fn fixed_target_space_pause_and_switch() {
    let mut app = simulation(DRY, None, None);
    let mut f = app.world_mut().resource_mut::<Flight>();
    f.globe();
    f.set_date(0.);
    f.clock.rate = 10800.;
    f.clock.paused = false;
    tick(&mut app, 0.);
    let generation = app.world().non_send_resource::<Surface>().generation;
    let initial = app.world().resource::<Flight>().pose;
    app.world_mut().resource_mut::<Flight>().toggle_frame();
    tick(&mut app, 0.);
    assert_eq!(app.world().resource::<Flight>().pose, initial);
    tick(&mut app, 1.);
    let f = app.world().resource::<Flight>();
    assert!((f.pose.site.lon - initial.site.lon - FRAC_PI_2).abs() < 1e-12);
    let hit = app
        .world()
        .non_send_resource::<Surface>()
        .pick(f.pose, CENTER)
        .unwrap();
    assert!((hit.lon - f.pose.site.lon).abs() < 1e-9);
    let mut f = app.world_mut().resource_mut::<Flight>();
    f.lock(hit, false);
    for _ in 0..12 {
        tick(&mut app, 0.1);
    }
    let f = app.world().resource::<Flight>();
    assert_eq!(f.clock.frame, Frame::Body);
    assert_eq!(f.pose.site.lon, hit.lon);
    let pose = f.pose;
    tick(&mut app, 1.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert_eq!(f.pose.site, pose.site);
    assert!(f.pose.sun.distance(pose.sun) > 1.);
    assert_eq!(f.pose.sun, f.state.sun);
    f.clock.paused = true;
    let frozen = (f.pose, f.state, f.clock);
    tick(&mut app, 10.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert_eq!((f.pose, f.state, f.clock), frozen);
    f.clock.paused = false;
    tick(&mut app, 1.);
    let mut f = app.world_mut().resource_mut::<Flight>();
    assert_eq!(f.clock.seconds, frozen.2.seconds + 10800.);
    assert_ne!(f.state, frozen.1);
    let cut = f.cut;
    f.switch(CHECK);
    tick(&mut app, 0.);
    let f = app.world().resource::<Flight>();
    assert!(f.cut > cut && f.target.is_none());
    assert_eq!(f.clock, Clock::default());
    assert_eq!(f.state.rotation, bevy_math::DQuat::IDENTITY);
    assert_ne!(
        app.world().non_send_resource::<Surface>().generation,
        generation
    );
}

#[test]
fn recording_rate_pause_jump_and_seek() {
    let mut app = simulation(DRY, None, None);
    let mut f = app.world_mut().resource_mut::<Flight>();
    f.globe();
    f.set_date(100.);
    f.clock.paused = false;
    f.clock.rate = 60.;
    f.toggle_frame();
    let mut csv = Vec::new();
    writeln!(csv, "{HEADER}").unwrap();
    for i in 0..=5 {
        tick(&mut app, if i == 0 { 0. } else { 1. });
        let mut f = app.world_mut().resource_mut::<Flight>();
        match i {
            1 => f.clock.rate = 600.,
            2 => f.clock.paused = true,
            3 => f.set_date(-400.),
            4 => {
                f.toggle_frame();
                f.clock.paused = false;
            }
            _ => {}
        }
        tick(&mut app, 0.);
        app.world()
            .resource::<Flight>()
            .write(&mut csv, i as f64)
            .unwrap();
    }
    let text = String::from_utf8(csv).unwrap();
    let parse = |s: &str| Track::parse(s, &Catalog::default());
    for bad in [
        text.replace(",81723,", ",9,"),
        text.replace(",space,", ",other,"),
        text.replace(",date,", ",unknown,"),
        text.replace(",2,100,60,", ",3,100,60,"),
        text.replace(",2,100,60,", ",2,NaN,60,"),
    ] {
        assert!(parse(&bad).is_err());
    }
    let tr = parse(&text).unwrap();
    assert_eq!(tr.at(1.5).clock.seconds, 460.);
    assert_eq!(tr.at(1.5).clock.rate, 600.);
    assert_eq!(tr.at(2.99).clock.seconds, 760.);
    assert_eq!(tr.at(3.).clock.seconds, -400.);
    assert_eq!(tr.at(3.5).clock.frame, Frame::Space);
    assert_eq!(tr.at(4.5).clock.frame, Frame::Body);
    let expected = tr.sample(1.5);
    let mut replay = simulation(DRY, Some(tr), None);
    tick(&mut replay, 1.5);
    let mut f = replay.world_mut().resource_mut::<Flight>();
    assert_eq!(f.pose, expected);
    f.toggle_playback();
    tick(&mut replay, 1.);
    let mut f = replay.world_mut().resource_mut::<Flight>();
    assert_eq!(f.pose, expected);
    assert_eq!(f.clock.seconds, 460.);
    let cut = f.cut;
    f.toggle_playback();
    tick(&mut replay, 2.);
    let mut f = replay.world_mut().resource_mut::<Flight>();
    assert!(f.cut > cut);
    assert_eq!(f.clock.seconds, -400.);
    let cut = f.cut;
    f.seek(1.5);
    tick(&mut replay, 0.);
    let f = replay.world().resource::<Flight>();
    assert_eq!(f.pose, expected);
    assert!(f.cut > cut);
}

#[test]
fn sparse_space_replay_keeps_full_turns() {
    let track = Track::tour("spin", DRY).unwrap();
    let initial = track.sample(0.);
    // Include a visible terminator on the airless body's rotating disc.
    for t in [0., 1.5, 3., 6., 12.] {
        let pose = track.sample(t);
        let incidence = pose.sun.dot(pose.site.enu()[2]);
        assert!((0.1..0.9).contains(&incidence));
    }
    assert!((track.sample(1.5).site.lon - initial.site.lon - FRAC_PI_2).abs() < 1e-12);
    assert!(
        track
            .sample(6.)
            .site
            .ecef(DRY.shape)
            .distance(initial.site.ecef(DRY.shape))
            < 1e-6
    );
}

#[cfg(feature = "earth-data")]
#[test]
fn same_planet_and_pick_at_different_rates() {
    let run = |fps: i32, replay: bool| {
        let tour = Track::tour("spin", EARTH).unwrap();
        let first = tour.at(0.);
        let mut app = simulation(EARTH, replay.then_some(tour), None);
        if !replay {
            let mut f = app.world_mut().resource_mut::<Flight>();
            f.take_over();
            f.pose = first.pose;
            f.clock = Clock {
                frame: Frame::Body,
                ..first.clock
            };
            tick(&mut app, 0.);
            app.world_mut().resource_mut::<Flight>().toggle_frame();
        }
        let generation = app.world().non_send_resource::<Surface>().generation;
        for _ in 0..3 * fps {
            tick(&mut app, 1. / f64::from(fps));
        }
        let f = app.world().resource::<Flight>();
        let (state, clock, pose) = (f.state, f.clock, f.pose);
        let mut surface = app.world_mut().non_send_resource_mut::<Surface>();
        assert_eq!(surface.generation, generation);
        surface.settle(pose);
        let hit = surface.pick(pose, CENTER).unwrap();
        assert!((hit.lon - pose.site.lon).abs() < 1e-9);
        assert_eq!(state.sun, pose.sun);
        let mut csv = Vec::new();
        app.world()
            .resource::<Flight>()
            .write(&mut csv, 0.)
            .unwrap();
        assert!(
            String::from_utf8(csv)
                .unwrap()
                .contains(",space,date,5102019,")
        );
        (state, clock, pose, hit)
    };
    let (state, clock, pose, hit) = run(30, true);
    for (fps, replay) in [(24, false), (60, false), (120, true)] {
        let (s, c, p, h) = run(fps, replay);
        assert_eq!(s, state);
        assert_eq!(clock, c);
        assert_eq!(p.photo, pose.photo);
        assert!(p.site.ecef(WGS84).distance(pose.site.ecef(WGS84)) < 0.001);
        assert!(hit.ecef(WGS84).distance(h.ecef(WGS84)) < 0.01);
    }
}

#[cfg(feature = "earth-data")]
#[test]
fn tagged_legacy_preserves_pose_and_sun() {
    let old = Track::parse(include_str!("../../docs/m11/A1.csv"), &Catalog::default()).unwrap();
    let frame = old.at(0.);
    assert_eq!(frame.clock, Clock::default());
    assert_eq!(old.sample(0.), preset(EARTH, 2));
}

#[cfg(feature = "earth-data")]
#[test]
fn weather_tours_round_trip_without_wall_time() {
    use crate::weather::{SEED, Weather};
    for (name, rate) in [("weather", 60.), ("sea", 1.)] {
        let track = Track::tour(name, EARTH).unwrap();
        assert_eq!(track.sample(0.).site, track.sample(4.).site);
        assert_ne!(track.sample(4.).site, track.sample(8.).site);
        let mut file = Vec::new();
        writeln!(file, "{HEADER}").unwrap();
        for t in [0., 4., 8.] {
            track.write_at(&mut file, t, track.sample(t)).unwrap();
        }
        let replay =
            Track::parse(std::str::from_utf8(&file).unwrap(), &Catalog::default()).unwrap();
        for t in [7.5, 0., 3.25, 4., 7.5] {
            let sample = replay.at(t);
            assert_eq!(sample.clock.seconds, t * rate);
            assert_eq!(sample.clock.lighting, Lighting::Manual);
            assert_eq!(
                Weather::at(sample.clock.seconds, SEED),
                Weather::at(track.seconds(t), SEED)
            );
        }
    }
}
