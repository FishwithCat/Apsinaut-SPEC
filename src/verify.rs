use crate::{flight::*, geo::*, render::*, surface::Surface};
use bevy_math::DVec3;
use std::{
    fs::File,
    io::{BufWriter, Write},
};

// Independent CPU reference. On a sphere use the analytic dip, otherwise
// transform the ECEF ray to the unit sphere and measure closest approach.
fn horizon(earth: Earth, p: Pose, x: f64) -> f64 {
    let [right, up, forward] = p.camera();
    let focal = WIDTH as f64 * 0.5 / (0.5 * HFOV.to_radians()).tan();
    let center = forward + right * (x - WIDTH as f64 * 0.5) / focal;
    let axes = DVec3::new(earth.a, earth.a, earth.b);
    let eye = p.site.ecef(earth) / axes;
    let dip = (R / (R + p.site.h)).acos();
    let mut low = 0.;
    let mut high = HEIGHT as f64;
    for _ in 0..48 {
        let y = (low + high) * 0.5;
        let ray = center + up * (HEIGHT as f64 * 0.5 - y) / focal;
        let hit = if earth == SPHERE {
            ray.normalize().dot(p.site.enu()[2]) <= -dip.sin()
        } else {
            let d = (ray / axes).normalize();
            let t = -eye.dot(d);
            t > 0. && (eye + t * d).length_squared() <= 1.
        };
        if hit { high = y } else { low = y }
    }
    high
}

pub fn screenshot(renderer: &Renderer, name: &str) -> Result<(), png::EncodingError> {
    let file = BufWriter::new(File::create(format!("runs/{name}.png"))?);
    let mut encoder = png::Encoder::new(file, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header()?.write_image_data(&renderer.pixels())
}

// Broad colour checks on fixed views catch missing data, lighting or sky.
// They intentionally leave room for GPU rounding and material adjustments.
fn check_view(key: u8, rgba: &[u8]) {
    let mean = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>, channel: usize| {
        let count = xs.len() * ys.len();
        let mut sum = 0_u64;
        for y in ys {
            for x in xs.clone() {
                sum += u64::from(rgba[(y * WIDTH as usize + x) * 4 + channel]);
            }
        }
        (sum / count as u64) as i32
    };
    let sky = mean(0..1600, 0..80, 2);
    match key {
        1 => {
            assert!(sky > 120);
            assert!(mean(0..1600, 800..1000, 0) > mean(0..1600, 800..1000, 2));
        }
        7 => assert!(sky > 35),
        2 => assert!((70..145).contains(&sky)),
        3 => assert!((10..70).contains(&sky)),
        4 => assert!(mean(570..860, 220..620, 0) > mean(1200..1600, 220..620, 0) + 20),
        5 => {
            assert!(sky < 5 && mean(0..1600, 800..1000, 2) < 5);
            let mut warm = 0;
            let mut cool = 0;
            for &[r, _, b, _] in rgba.as_chunks::<4>().0 {
                if r.saturating_sub(b) > 40 {
                    warm += 1;
                }
                if b.saturating_sub(r) > 40 {
                    cool += 1;
                }
            }
            assert!(warm > 1000 && cool > 1000, "missing sunset layers");
        }
        _ => unreachable!(),
    }
}

pub fn run(detail: Option<&std::path::Path>) -> Result<(), Box<dyn std::error::Error>> {
    let mut terrain = Surface::new(detail);
    let renderer = pollster::block_on(Renderer::new(None, true));
    for earth in [SPHERE, WGS84] {
        for h in [1.7, 10000., 30000., 100000., 400000., 800000.] {
            let dip = (R / (R + h)).acos().to_degrees();
            let p = Pose::new(h, -dip);
            renderer.draw(
                earth,
                p,
                Mode {
                    mask: true,
                    ..Default::default()
                },
                &terrain,
            );
            let pixels = renderer.pixels();
            let mut worst = 0_f64;
            for x in 0..WIDTH {
                let on = |y: u32| pixels[(4 * (y * WIDTH + x)) as usize] > 127;
                let row = (0..HEIGHT).find(|y| on(*y)).expect("missing sea");
                assert!(row > 0 && (row..HEIGHT).all(on), "broken silhouette");
                let expected = horizon(earth, p, x as f64 + 0.5);
                worst = worst.max((row as f64 - expected).abs());
            }
            println!(
                "{} h={h} sphere_dip={dip:.6}° diameter={:.6}° max_error={worst:.6}px",
                if earth == SPHERE { "sphere" } else { "WGS84" },
                180. - 2. * dip
            );
            assert!(worst <= 1.0);
        }
    }
    let mut track = BufWriter::new(File::create("runs/presets.csv")?);
    writeln!(track, "name,{HEADER}")?;
    for (name, key) in [
        ("G1", 1),
        ("G2", 7),
        ("O1", 4),
        ("O2", 5),
        ("10km", 2),
        ("30km", 3),
    ] {
        let mut pose = preset(WGS84, key);
        terrain.settle(pose);
        if matches!(key, 1 | 7) {
            place(&mut pose, terrain.ground, 0.);
            terrain.reproject(pose);
        }
        println!(
            "{name} L{} {} tiles h={}",
            terrain.level,
            terrain.visible.len(),
            pose.site.h
        );
        write!(track, "{name},")?;
        write_sample(&mut track, 0., pose)?;
        let mut times = Vec::new();
        for i in 0..40 {
            renderer.draw(WGS84, pose, Mode::default(), &terrain);
            if let Some(ms) = renderer.finish_ms()
                && i >= 10
            {
                times.push(ms);
            }
        }
        if !times.is_empty() {
            times.sort_by(f64::total_cmp);
            println!(
                "{name} GPU p50 {:.3} ms p95 {:.3} ms",
                times[times.len() / 2],
                times[times.len() * 95 / 100]
            );
        }
        screenshot(&renderer, name)?;
        let lookup = renderer.pixels();
        renderer.draw(WGS84, pose, Mode::default(), &terrain);
        assert!(renderer.pixels() == lookup, "stationary {name} changed");
        if key == 4 {
            // Keep the land/ocean contrast test independent of cloud cover.
            let mut clear_pose = pose;
            clear_pose.photo.clear = true;
            renderer.draw(WGS84, clear_pose, Mode::default(), &terrain);
            let clear = renderer.pixels();
            check_view(key, &clear);
            let mut bright = 0;
            let mut dark = 0;
            for (a, b) in lookup
                .as_chunks::<4>()
                .0
                .iter()
                .zip(clear.as_chunks::<4>().0)
            {
                bright += usize::from(a[0].saturating_sub(b[0]) > 50);
                dark += usize::from(b[2].saturating_sub(a[2]) > 10);
            }
            println!("O1 cloud highlights {bright}, shadow pixels {dark}");
            assert!(bright > 30000 && dark > 1000);
        } else {
            check_view(key, &lookup);
        }
        if matches!(key, 1 | 4 | 5) {
            let mut direct = Vec::new();
            for i in 0..8 {
                renderer.draw(
                    WGS84,
                    pose,
                    Mode {
                        integrate_sun: true,
                        ..Default::default()
                    },
                    &terrain,
                );
                if let Some(ms) = renderer.finish_ms()
                    && i >= 2
                {
                    direct.push(ms);
                }
            }
            direct.sort_by(f64::total_cmp);
            let marched = renderer.pixels();
            let mut error = 0_u64;
            let mut peak = 0;
            for (&a, &b) in lookup.iter().zip(&marched) {
                let delta = a.abs_diff(b);
                peak = peak.max(delta);
                error += u64::from(delta);
            }
            let mae = error as f64 / (WIDTH * HEIGHT * 3) as f64;
            println!(
                "{name} direct sun GPU p50 {} ms, RGB MAE {mae:.4}/255, peak {peak}",
                direct
                    .get(direct.len() / 2)
                    .map_or_else(|| "n/a".into(), |v| format!("{v:.3}"))
            );
            assert!(mae < 0.5 && peak <= 12, "sun transmission mismatch");
        }
    }
    continuity(&renderer, &mut terrain);
    for t in [22., 24., 25., 26., 27., 28., 29., 30., 31., 32.] {
        let mut pose = demo(t);
        terrain.settle(pose);
        place(&mut pose, terrain.ground, t);
        terrain.reproject(pose);
        println!("cloud {t} h={}", pose.site.h);
        renderer.draw(WGS84, pose, Mode::default(), &terrain);
        screenshot(&renderer, &format!("cloud-{t}"))?;
    }
    let coast = preset(WGS84, 8);
    terrain.settle(coast);
    renderer.draw(WGS84, coast, Mode::default(), &terrain);
    screenshot(&renderer, "coast")?;
    let glint = |pose| {
        let mut pose: Pose = pose;
        pose.photo.clear = true;
        renderer.draw(WGS84, pose, Mode::default(), &terrain);
        renderer.pixels().as_chunks::<4>().0[..(WIDTH * HEIGHT / 2) as usize]
            .iter()
            .filter(|c| c[0] > 180 && c[1] > 165)
            .count()
    };
    let lit = glint(coast);
    let mut side = coast;
    let up = coast.site.enu()[2];
    side.sun = 2. * up.dot(coast.sun) * up - coast.sun;
    let unlit = glint(side);
    println!("Coast bright pixels: facing {lit}, opposite {unlit}");
    assert!(lit > unlit + 10000);
    ground_checks(&renderer, &mut terrain)?;
    write!(track, "coast,")?;
    write_sample(&mut track, 0., coast)?;
    track.flush()?;
    for (name, t) in [
        ("surface", 0.),
        ("stride", 7.),
        ("ascent", 35.),
        ("nadir", 55.),
        ("limb", 75.),
    ] {
        let mut pose = demo(t);
        terrain.settle(pose);
        place(&mut pose, terrain.ground, t);
        terrain.reproject(pose);
        renderer.draw(WGS84, pose, Mode::default(), &terrain);
        screenshot(&renderer, name)?;
    }
    renderer.draw(
        WGS84,
        demo(75.),
        Mode {
            grid: true,
            ..Default::default()
        },
        &terrain,
    );
    screenshot(&renderer, "grid")?;
    // Same light and viewpoint in both modes for inspecting the regional DSM.
    let mut regional = preset(WGS84, 4);
    regional.site = Site {
        lat: 19.79_f64.to_radians(),
        lon: (-155.47_f64).to_radians(),
        h: 5600.,
    };
    regional.pitch = (-27_f64).to_radians();
    terrain.settle(regional);
    renderer.draw(WGS84, regional, Mode::default(), &terrain);
    screenshot(&renderer, "MaunaKea")?;
    println!(
        "Mauna Kea L{} {} tiles",
        terrain.level,
        terrain.visible.len()
    );
    coverage(&renderer, &mut terrain)?;
    terrain.settle(demo(0.));
    if terrain.level == 20 {
        elevation(
            &mut terrain,
            BufWriter::new(File::create("runs/elevation.csv")?),
        )?;
    }
    Ok(())
}

// Nadir's entire frustum intersects Earth at these altitudes. Validate the
// actual reverse-Z attachment before analytic ocean or the colour map can
// conceal gaps. Keep streaming during jumps, then check the settled cut too.
fn coverage(renderer: &Renderer, terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    let mut report = BufWriter::new(File::create("runs/coverage.csv")?);
    writeln!(
        report,
        "case,latitude_deg,longitude_deg,height_m,ground_m,level,drawn,pending,uncovered"
    )?;
    let mut frames = 0;
    let mut holes = 0;
    let mut check = |label: &str, mut p: Pose, wait: bool| {
        p.pitch = -std::f64::consts::FRAC_PI_2;
        if wait {
            terrain.settle(p)
        } else {
            terrain.update(p)
        }
        p.site.h = p.site.h.max(terrain.ground + 1.7);
        terrain.reproject(p);
        renderer.draw(
            WGS84,
            p,
            Mode {
                coverage: true,
                ..Default::default()
            },
            terrain,
        );
        let missing = renderer
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] == 0)
            .count();
        frames += 1;
        holes += missing;
        writeln!(
            report,
            "{label},{},{},{},{},{},{},{},{missing}",
            p.site.lat.to_degrees(),
            p.site.lon.to_degrees(),
            p.site.h,
            terrain.ground,
            terrain.level,
            terrain.visible.len(),
            terrain.pending()
        )?;
        if missing > 0 {
            screenshot(renderer, &format!("gap-{frames}"))?
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    };
    let mut p = demo(0.);
    for h in [
        1.7, 1300., 2000., 10000., 30000., 100000., 400000., 800000., 400000., 30000., 2000., 1.7,
    ] {
        p.site.h = h;
        check("vertical", p, false)?;
    }
    for (name, lat, lon, h) in [
        ("date-line", 66., 180., 20000.),
        ("north", 90., 0., 400000.),
        ("south", -90., 0., 12000.),
        ("face", 28., 45., 45000.),
        (
            "corner",
            1_f64.atan2(2_f64.sqrt()).to_degrees(),
            135.,
            150000.,
        ),
        ("regional", 19.82, -155.47, 4800.),
        ("summit", 19.403315589686887, -155.29243806030556, 1300.),
    ] {
        for delta in [-0.01_f64, -0.0001, 0., 0.0001, 0.01] {
            let (lat, lon) = if lat.abs() == 90. {
                (
                    lat - delta.abs() * lat.signum(),
                    if delta > 0. { 180. } else { 0. },
                )
            } else {
                (lat, lon + delta)
            };
            p.site = Site {
                lat: lat.to_radians(),
                lon: ((lon + 180.).rem_euclid(360.) - 180.).to_radians(),
                h,
            };
            check(name, p, delta == 0.)?;
        }
    }
    report.flush()?;
    println!("Mesh coverage: {frames} frames, {holes} uncovered pixels");
    assert_eq!(holes, 0, "uncovered terrain before ocean pass");
    Ok(())
}

// Predict the parallax of real rasterized stone fragments for a lateral
// step. Ignore silhouette pixels (disocclusion) and allow a pixel for the
// quantized reciprocal depth. This also catches camera-locked scatter.
fn ground_checks(
    renderer: &Renderer,
    terrain: &mut Surface,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut p = preset(WGS84, 7);
    terrain.settle(p);
    p.site.h = terrain.ground + 1.7;
    terrain.reproject(p);
    let probe = |p: Pose, s: &Surface| {
        renderer.draw(
            WGS84,
            p,
            Mode {
                ground_probe: true,
                ..Default::default()
            },
            s,
        );
        renderer.pixels()
    };
    let start = probe(p, terrain);
    let pixels = start.as_chunks::<4>().0;
    let w = WIDTH as usize;
    let shadow = |rows: std::ops::Range<usize>| {
        pixels[rows.start * w..rows.end * w]
            .iter()
            .filter(|c| c[1] > 210 && c[0] == 0)
            .count()
    };
    let near = shadow(760..1000);
    let far = shadow(220..470);
    if terrain.level == 20 {
        let mut next = p;
        let step = 0.18;
        next.site = WGS84.site(p.site.ecef(WGS84) + step * p.camera()[0]);
        terrain.settle(next);
        let moved = probe(next, terrain);
        let focal = WIDTH as f64 * 0.5 / (0.5 * HFOV.to_radians()).tan();
        let mut samples = 0;
        let mut found = 0;
        for y in 1..HEIGHT as usize - 1 {
            for x in 2..w - 2 {
                let i = y * w + x;
                if [i, i - 2, i + 2, i - w, i + w]
                    .iter()
                    .any(|&j| pixels[j][0] == 0)
                {
                    continue;
                }
                let inverse = ((pixels[i][2] as f64 / 255. + 0.055) / 1.055).powf(2.4);
                let shift = (focal * step * inverse).round() as usize;
                if shift + 1 > x {
                    continue;
                }
                samples += 1;
                if (i - shift - 1..=i - shift + 1).any(|j| moved[j * 4] > 0) {
                    found += 1;
                }
            }
        }
        println!("G2 18 cm parallax: {found}/{samples}, shadow pixels near {near}, far {far}");
        assert!(near > 2000 && far > 10000 && samples > 2000 && found * 100 > samples * 95);
        terrain.settle(p);
        assert!(probe(p, terrain) == start, "ground changed after return");
    } else {
        assert!(pixels.iter().all(|c| c[0] == 0), "stones on fallback mesh");
    }
    let mut report = BufWriter::new(File::create("runs/walk.csv")?);
    writeln!(report, "seconds,height_m,agl_m,level,travel_m")?;
    let mut last = None;
    let mut travel = 0.;
    let mut max_step = 0f64;
    for i in 0..=560 {
        let t = i as f64 * 0.25;
        let mut walk = rim_walk(t, p.sun);
        terrain.settle(walk);
        walk.site.h = terrain.ground + 1.7;
        let xyz = walk.site.ecef(WGS84);
        if let Some(prev) = last {
            travel += xyz.distance(prev);
            max_step = max_step.max(xyz.distance(prev));
        }
        last = Some(xyz);
        writeln!(
            report,
            "{t},{:.6},{:.6},{},{travel:.6}",
            walk.site.h,
            walk.site.h - terrain.ground,
            terrain.level
        )?;
        if i % 140 == 0 {
            terrain.reproject(walk);
            renderer.draw(WGS84, walk, Mode::default(), terrain);
            screenshot(renderer, &format!("walk-{t}"))?;
        }
    }
    report.flush()?;
    println!("Rim walk 561 samples, {travel:.3} m, largest 0.25 s step {max_step:.3} m");
    assert!((195.0..220.0).contains(&travel) && max_step < 1.);
    Ok(())
}

// Intersect the finest available terrain triangles via the same contact
// query as the walker. Stones and procedural normals never enter this test.
fn elevation(terrain: &mut Surface, mut out: impl Write) -> std::io::Result<()> {
    let mut pack = crate::tiles::Source::open(Some(&crate::surface::detail_path()));
    let mut lines = include_str!("../assets/checkpoints.csv").lines();
    writeln!(
        out,
        "{},level,mesh_m,abs_error_m,settled_level,settled_mesh_m",
        lines.next().unwrap()
    )?;
    let mut errors = Vec::new();
    for line in lines {
        let v: Vec<f64> = line.split(',').map(|x| x.parse().unwrap()).collect();
        let mut p = preset(WGS84, 4);
        p.site = Site {
            lat: v[2].to_radians(),
            lon: v[3].to_radians(),
            h: 1500.,
        };
        terrain.settle(p);
        let up = p.site.enu()[2];
        let key = (0..=20)
            .rev()
            .map(|l| crate::tiles::Key::at(up, l))
            .find(|k| pack.entries.contains_key(k))
            .unwrap();
        let mesh = pack
            .read(key)?
            .ground(p.site, &terrain.patterns[0])
            .expect("DEM point inside tile");
        let e = (v[4] + v[5] - mesh).abs();
        errors.push(e);
        writeln!(
            out,
            "{line},{},{mesh:.6},{e:.6},{},{:.6}",
            key.level, terrain.level, terrain.ground
        )?;
        assert!(key.level > 9);
    }
    errors.sort_by(f64::total_cmp);
    let p95 = errors[(95 * errors.len()).div_ceil(100) - 1];
    println!(
        "{} DEM centres, {} within 1 m, p95 {p95:.5} m, max {:.5} m",
        errors.len(),
        errors.iter().filter(|&&e| e <= 1.).count(),
        errors.last().unwrap()
    );
    assert!(errors.len() >= 20 && p95 <= 1.);
    out.flush()
}

#[test]
fn dem_accuracy() {
    let mut surface = Surface::new(Some(&crate::surface::detail_path()));
    elevation(&mut surface, std::io::sink()).unwrap();
}

// Cross the shell in both directions without changing the viewing angle.
// A hard switch between cloud models would show up even for a 20 cm step.
fn continuity(renderer: &Renderer, terrain: &mut Surface) {
    let draw = |pose, surface: &Surface| {
        renderer.draw(WGS84, pose, Mode::default(), surface);
        renderer.pixels()
    };
    for (t, h) in [(23., 2000.), (26., 3000.), (28., 4000.)] {
        let mut p = demo(t);
        // Crossing the scaled ellipsoidal shell is not exactly a geodetic
        // height change. Solve for the shell radius at this latitude.
        let axes = DVec3::new(WGS84.a, WGS84.a, WGS84.b);
        p.site.h = h;
        for _ in 0..3 {
            p.site.h += h - ((p.site.ecef(WGS84) / axes).length() - 1.) * WGS84.a;
        }
        p.site.h -= 0.1;
        terrain.settle(p);
        let old_tiles = terrain.visible.clone();
        let old_casters = terrain.casters.clone();
        let before = draw(p, terrain);
        let mut moved = p;
        moved.site.h += 0.2;
        let after = draw(moved, terrain);
        let difference = before
            .iter()
            .zip(after)
            .map(|(a, b)| u64::from(a.abs_diff(b)))
            .sum::<u64>() as f64
            / (WIDTH * HEIGHT * 3) as f64;
        assert!(difference < 1.0);
        let mut turn = p;
        turn.yaw += 2.5;
        terrain.settle(turn);
        renderer.draw(WGS84, turn, Mode::default(), terrain);
        terrain.settle(p);
        assert!(old_tiles == terrain.visible, "terrain changed after turn");
        assert!(old_casters == terrain.casters, "casters changed after turn");
        let returned = draw(p, terrain);
        // A different sequence of Metal draws can round a few terrain
        // channels to the adjacent sRGB code. Check stationary frames
        // separately so even one unstable pixel is still caught.
        let delta = before.iter().zip(&returned).map(|(a, b)| a.abs_diff(*b));
        let n = delta.clone().filter(|d| *d > 0).count();
        let peak = delta.max().unwrap();
        println!(
            "Shell {h} m, 20 cm step RGB MAE {difference:.5}/255, turn/return {n} changed channels, peak {peak}"
        );
        assert!(peak <= 1 && n <= (WIDTH * HEIGHT * 3 / 10000) as usize);
        assert!(returned == draw(p, terrain), "stationary cloud changed");
    }
    let mut p = preset(WGS84, 2);
    terrain.settle(p);
    let mut last = 0;
    for ev in [-1., 0., 1.] {
        p.photo.ev = ev;
        let sum = draw(p, terrain).into_iter().map(u64::from).sum::<u64>();
        assert!(sum > last);
        last = sum;
    }
}
