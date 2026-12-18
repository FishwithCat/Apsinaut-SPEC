//! Reproducible real-time and offline comparisons at identical 30 Hz poses.
use crate::{bodies::*, flight::*, geo::*, render::*, surface::Surface, verify::screenshot};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
    time::Instant,
};

const DYNAMIC: [(&str, usize); 4] = [("day", 12), ("spin", 12), ("weather", 8), ("sea", 8)];
const DAWN: [(&str, usize); 7] = [
    ("valley", 4),
    ("peak", 4),
    ("10km", 4),
    ("30km", 4),
    ("100km", 4),
    ("400km", 4),
    ("disc", 4),
];

const SEGMENTS: [(&str, usize); 17] = [
    ("A1", 8),
    ("A2", 8),
    ("up", 10),
    ("down", 5),
    ("O1", 3),
    ("scan", 20),
    ("base", 4),
    ("hover", 2),
    ("top", 4),
    ("turn", 3),
    ("return", 4),
    ("mountain", 20),
    ("coast", 12),
    ("wind-up", 10),
    ("wind-down", 5),
    ("wind-hover", 2),
    ("wind-turn", 3),
];

fn pose_at(segment: &str, t: f64, scan: &Track) -> Pose {
    match segment {
        "A1" | "A2" => {
            let mut p = preset(EARTH, if segment == "A1" { 2 } else { 3 });
            let side = p.site.h * 0.12 * (smooth((t - 3.) / 1.5) - smooth((t - 4.5) / 1.5));
            p.site.lat -= side * p.yaw.sin() / R;
            p.site.lon += side * p.yaw.cos() / (R * p.site.lat.cos());
            p.yaw += 24_f64.to_radians() * (smooth((t - 0.5) / 2.5) - smooth((t - 6.) / 0.45));
            p
        }
        "up" => demo(22. + t),
        "down" => demo(94. + t),
        "base" | "hover" | "top" | "turn" | "return" => {
            let mut p = demo(25.);
            p.pitch = (-5_f64).to_radians();
            p.site.h = match segment {
                "base" => 1900. + 200. * smooth(t / 4.),
                "hover" => 2820.,
                "top" => {
                    p.site.lon += 1800. * smooth(t / 4.) / (R * p.site.lat.cos());
                    3980.
                }
                "turn" => {
                    p.yaw += 155_f64.to_radians() * smooth((t - 1.) / 0.4);
                    3300. + 1100. * smooth(t)
                }
                _ => 3500. + 1000. * (smooth(t / 2.) - smooth((t - 2.) / 2.)),
            };
            p
        }
        "coast" => {
            let mut p = japan();
            let progress = smooth(t / 12.);
            p.site.lon += (0.18 * smooth(t / 3.) + 4.9 * progress * progress).to_radians();
            p.site.lat += (0.24 * (smooth(t / 5.) - smooth((t - 6.) / 3.))).to_radians();
            p.site.h = 12000. + 388000. * smooth((t - 1.) / 10.);
            p.pitch = (-90. + 38. * progress).to_radians();
            p.yaw = 90_f64.to_radians();
            p
        }
        "O1" => preset(EARTH, 4),
        "scan" => scan.sample(t),
        "mountain" => crate::diagnostics::mountain(t),
        _ => crate::diagnostics::dawn(segment, t),
    }
}

fn japan() -> Pose {
    let mut p = Pose::new(400000., -90.);
    p.site.lat = 35.3606_f64.to_radians();
    p.site.lon = 138.7274_f64.to_radians();
    let [east, north, up] = p.site.enu();
    p.sun = (up + east * 0.72 - north * 0.35).normalize();
    p
}

fn orbit(renderer: &Renderer, terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    let mut csv = BufWriter::new(File::create("runs/orbit.csv")?);
    writeln!(
        csv,
        "view,ready,wanted,failed,stable,source,metal_bytes,peak_upload,frames"
    )?;
    let mut views = Vec::new();
    for km in [100, 200, 400, 800, 1000, 36000] {
        for (name, pitch) in [("nadir", -90_f64), ("slant", -51.)] {
            if km == 36000 && name == "slant" {
                continue;
            }
            let mut p = japan();
            p.site.h = f64::from(km) * 1000.;
            p.pitch = pitch.to_radians();
            p.yaw = 90_f64.to_radians();
            views.push((format!("{name}-{km}"), p));
        }
    }
    for (name, lat, lon) in [
        ("dateline", 0_f64, 180_f64),
        ("north", 90., 0.),
        ("south", -90., 0.),
        ("corner", 35.26439, 45.),
        ("edge", 35.5, 143.533333),
    ] {
        let mut p = japan();
        p.site.lat = lat.to_radians();
        p.site.lon = lon.to_radians();
        p.sun = p.site.enu()[2];
        views.push((name.into(), p));
    }
    for (view, mut p) in views {
        terrain.settle(p);
        let start = Instant::now();
        let mut peak = 0;
        let mut frames = 0;
        loop {
            renderer.draw(p, Mode::default(), terrain);
            renderer.finish_ms();
            let status = renderer.imagery().unwrap();
            peak = peak.max(status.uploaded);
            frames += 1;
            if status.stable || start.elapsed().as_secs_f64() > 5. {
                writeln!(
                    csv,
                    "{view},{},{},{},{},{},{},{peak},{frames}",
                    status.ready,
                    status.wanted,
                    status.failed,
                    status.stable,
                    status.label,
                    renderer.metal_bytes()
                )?;
                break;
            }
        }
        screenshot(renderer, &view)?;
        let day = renderer.pixels();
        renderer.draw(p, Mode::default(), terrain);
        assert!(day == renderer.pixels(), "stationary image changed: {view}");
        p.sun = -p.sun;
        renderer.draw(p, Mode::default(), terrain);
        screenshot(renderer, &format!("{view}-night"))?;
    }
    Ok(())
}

fn mode(probe: Probe) -> Mode {
    Mode {
        probe,
        ..Mode::default()
    }
}

fn views(
    renderer: &Renderer,
    terrain: &mut Surface,
    ablate: bool,
) -> Result<(), png::EncodingError> {
    for (name, key) in [
        ("A1", 2),
        ("A2", 3),
        ("O1", 4),
        ("downward", 3),
        ("ridge", 4),
        ("up-184", 2),
        ("down-18", 2),
    ] {
        let mut p = preset(EARTH, key);
        if name == "downward" {
            p.pitch = -65_f64.to_radians();
        }
        if name == "ridge" {
            p.site = Site {
                lat: 19.79_f64.to_radians(),
                lon: (-155.47_f64).to_radians(),
                h: 5600.,
            };
            p.pitch = -27_f64.to_radians();
        }
        // Original peak-error frames, using the same placement as movie.
        if let Some(t) = match name {
            "up-184" => Some(22. + 184. / 30.),
            "down-18" => Some(94. + 18. / 30.),
            _ => None,
        } {
            p = demo(t);
            terrain.settle(p);
            place(&mut p, terrain.ground, t);
            terrain.reproject(p);
        } else {
            terrain.settle(p);
        }
        if renderer.reference_samples.is_some() {
            renderer.draw(p, mode(Probe::ReferenceColor), terrain);
            screenshot(renderer, &format!("{name}-reference"))?;
            continue;
        }
        renderer.draw(p, Mode::default(), terrain);
        for (suffix, probe) in [
            ("", Probe::Off),
            ("-clear", Probe::Off),
            ("-jitter", Probe::LegacyJitter),
            ("-linear", Probe::Bilinear),
            ("-undithered", Probe::NoDither),
            ("-stratified", Probe::Stratified),
        ] {
            if !ablate && !matches!(probe, Probe::Off) {
                continue;
            }
            p.photo.clear = suffix == "-clear";
            renderer.draw(p, mode(probe), terrain);
            screenshot(renderer, &format!("{name}{suffix}"))?;
        }
    }
    if !ablate && renderer.reference_samples.is_none() {
        for (name, duration) in DYNAMIC {
            let track = Track::tour(name, EARTH).unwrap();
            for t in [0, 3, 6, duration.min(9)] {
                let t = t as f64;
                let p = track.sample(t);
                terrain.settle(p);
                renderer.draw(
                    p,
                    Mode {
                        time: Some(track.seconds(t)),
                        ..Default::default()
                    },
                    terrain,
                );
                screenshot(renderer, &format!("{name}-{t}"))?;
            }
        }
    }
    Ok(())
}

pub fn run(
    name: &str,
    detail: Option<&Path>,
    selection: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let selected = selection.map_or_else(
        || SEGMENTS[..6].to_vec(),
        |list| {
            SEGMENTS
                .iter()
                .copied()
                .filter(|(s, _)| {
                    (list == "all"
                        && !matches!(*s, "mountain" | "coast")
                        && !s.starts_with("wind-"))
                        || list.split(',').any(|v| v == *s)
                })
                .chain(
                    DAWN.into_iter()
                        .filter(|(s, _)| list == "dawn" || list.split(',').any(|v| v == *s)),
                )
                .chain(
                    DYNAMIC
                        .into_iter()
                        .filter(|(s, _)| list.split(',').any(|v| v == *s)),
                )
                .collect()
        },
    );
    if let Some(list) = selection
        && (!matches!(name, "errors" | "errors16" | "bench" | "movie")
            || (!matches!(list, "all" | "dawn") && list.split(',').count() != selected.len()))
    {
        return Err("invalid --segments".into());
    }
    if name == "pack" {
        return export_pack(&mut Surface::new(EARTH, detail));
    }
    if !matches!(
        name,
        "everest"
            | "everest-movie"
            | "ground"
            | "ground-movie"
            | "orbit"
            | "weather"
            | "atlas"
            | "bench"
            | "movie"
            | "errors"
            | "errors16"
            | "views"
            | "ablate"
            | "reference"
    ) {
        return Err("unknown review mode".into());
    }
    let mut terrain = Surface::new(EARTH, detail);
    let mut renderer = pollster::block_on(Renderer::new(None, matches!(name, "bench" | "ground")));
    if name.starts_with("everest") {
        return crate::diagnostics::everest(&renderer, &mut terrain, name == "everest-movie");
    }
    if name.starts_with("ground") {
        return ground(&renderer, &mut terrain, name == "ground-movie");
    }
    if name == "weather" {
        return weather(&renderer, &mut terrain);
    }
    if name == "orbit" {
        return orbit(&renderer, &mut terrain);
    }
    if name == "atlas" {
        return atlas(&renderer, &mut terrain);
    }
    renderer.reference_samples = (name == "reference").then_some(4);
    if matches!(name, "views" | "ablate" | "reference") {
        return Ok(views(&renderer, &mut terrain, name == "ablate")?);
    }
    let reference = matches!(name, "errors" | "errors16").then(|| {
        let mut r = pollster::block_on(Renderer::new(None, false));
        r.reference_samples = Some(if name == "errors16" { 16 } else { 4 });
        r
    });
    let scan = Track::tour("scan", EARTH)?;
    let mut out = io::stdout().lock();
    let mut csv = BufWriter::new(File::create(format!("runs/{name}.csv"))?);
    writeln!(
        csv,
        "{}",
        match name {
            "bench" =>
                "segment,frame,cpu_ms,gpu_ms,frame_ms,cloud_ms,fused_ms,bypass_ms,metal_bytes",
            "errors" | "errors16" =>
                "segment,frame,opacity,reference,mae,delta_error,edge_pixels,edge_delta,luma_delta,luma_error_delta,origin_x,origin_y,origin_z",
            _ => "segment,frame,crc32",
        }
    )?;
    for (segment, duration) in selected {
        let dynamic = DYNAMIC
            .iter()
            .any(|(s, _)| *s == segment)
            .then(|| Track::tour(segment, EARTH))
            .transpose()?;
        let path = segment.strip_prefix("wind-").unwrap_or(segment);
        let pose = |t| {
            dynamic
                .as_ref()
                .map_or_else(|| pose_at(path, t, &scan), |d| d.sample(t))
        };
        let moving = (path != segment).then_some(match path {
            "up" => 22.,
            "down" => 94.,
            _ => 25.,
        });
        let draw_mode = |t, probe| Mode {
            time: moving
                .map(|start| start + t)
                .or_else(|| dynamic.as_ref().map(|track| track.seconds(t))),
            probe,
            ..Default::default()
        };
        let initial = pose(0.);
        terrain.settle(initial);
        let mut track = BufWriter::new(File::create(format!("runs/{segment}.csv"))?);
        writeln!(track, "{HEADER}")?;
        for _ in 0..if name == "bench" { 60 } else { 1 } {
            renderer.draw(initial, draw_mode(0., Probe::Off), &terrain);
            renderer.finish_ms();
        }
        let mut previous = vec![
            [0_i16; 3];
            if reference.is_some() {
                (WIDTH * HEIGHT) as usize
            } else {
                0
            }
        ];
        for i in 0..duration * 30 {
            let begin = Instant::now();
            let t = i as f64 / 30.;
            let mut p = pose(t);
            terrain.select_cut(p);
            if matches!(path, "up" | "down") {
                place(
                    &mut p,
                    terrain.ground,
                    if path == "up" { 22. + t } else { 94. + t },
                );
            }
            terrain.reproject(p);
            if let Some(r) = &reference {
                renderer.draw(p, draw_mode(t, Probe::Opacity), &terrain);
                let a = renderer.pixels();
                r.draw(p, draw_mode(t, Probe::Reference), &terrain);
                let b = r.pixels();
                let mut sums = [0_u64; 6];
                let (mut edges, mut local) = (0_u64, 0_u64);
                let luma = |p: &[u8; 4]| {
                    ((54 * p[0] as i32 + 183 * p[1] as i32 + 19 * p[2] as i32 + 128) >> 8) as i16
                };
                for ((x, y), last) in a
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(b.as_chunks::<4>().0)
                    .zip(&mut previous)
                {
                    let err = i16::from(x[3]) - i16::from(y[3]);
                    let l = luma(x);
                    let le = l - luma(y);
                    sums[0] += u64::from(x[3]);
                    sums[1] += u64::from(y[3]);
                    sums[2] += u64::from(err.unsigned_abs());
                    let diff = if i > 0 {
                        u64::from(err.abs_diff(last[0]))
                    } else {
                        0
                    };
                    if (26..230).contains(&y[3]) {
                        edges += 1;
                        local += diff;
                    }
                    sums[3] += diff;
                    if i > 0 {
                        sums[4] += u64::from(l.abs_diff(last[1]));
                        sums[5] += u64::from(le.abs_diff(last[2]));
                    }
                    *last = [err, l, le];
                }
                let [a, b, e, d, l, le] =
                    sums.map(|x| x as f64 / (255. * f64::from(WIDTH * HEIGHT)));
                let edge = local as f64 / (255. * edges.max(1) as f64);
                let [x, y, z] =
                    crate::terrain::mesh_origin(EARTH.shape, p.site, terrain.ground).to_array();
                writeln!(
                    csv,
                    "{segment},{i},{a:.8},{b:.8},{e:.8},{d:.8},{edges},{edge:.8},{l:.8},{le:.8},{x},{y},{z}"
                )?;
            } else {
                renderer.draw(p, draw_mode(t, Probe::Off), &terrain);
                if name == "bench" {
                    let cpu = begin.elapsed().as_secs_f64() * 1000.;
                    let [gpu, cloud, fused] = renderer
                        .finish_passes()
                        .ok_or("GPU timestamps unavailable")?;
                    let frame = begin.elapsed().as_secs_f64() * 1000.;
                    renderer.draw(p, draw_mode(t, Probe::SkipReconstruction), &terrain);
                    let bypass = renderer.finish_passes().unwrap()[2];
                    writeln!(
                        csv,
                        "{segment},{i},{cpu:.6},{gpu:.6},{frame:.6},{cloud:.6},{fused:.6},{bypass:.6},{}",
                        renderer.metal_bytes()
                    )?;
                } else {
                    let pixels = renderer.pixels();
                    writeln!(csv, "{segment},{i},{:08x}", crc32fast::hash(&pixels))?;
                    out.write_all(&pixels)?;
                }
            }
            if let Some(start) = moving {
                write_moving(&mut track, t, p, EARTH, start + t)?;
            } else if let Some(d) = &dynamic {
                d.write_at(&mut track, t, p)?;
            } else {
                write_sample(&mut track, t, p, EARTH)?;
            }
        }
        track.flush()?;
        csv.flush()?;
        eprintln!("{segment} {duration}s");
    }
    Ok(())
}

#[test]
fn turn_returns_to_locked_preset() {
    let scan = Track::tour("scan", EARTH).unwrap();
    for (name, key) in [("A1", 2), ("A2", 3)] {
        let locked = preset(EARTH, key);
        assert_eq!(pose_at(name, 0., &scan), locked);
        assert_ne!(pose_at(name, 4., &scan).site, locked.site);
        assert_eq!(pose_at(name, 7., &scan), locked);
    }
}

// Render the same settled cut with each material. Only the verification
// driver waits for imagery, and always draws through the live renderer.
fn atlas(renderer: &Renderer, terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    let mut out = BufWriter::new(File::create("runs/atlas.csv")?);
    writeln!(
        out,
        "site,latitude,longitude,height_m,ground_m,cover,level,tiles,cut_crc,ready,wanted,failed,first_ms,full_ms,source,base_crc,hd_crc,mesh_crc,arrival_crc"
    )?;
    for (name, lat, lon, h) in [
        ("fuji", 35.3606_f64, 138.7274_f64, 12000.),
        ("wenchang", 19.614, 110.951, 12000.),
        ("return", 35.3606, 138.7274, 12000.),
        ("dead-sea", 31.5, 35.5, 12000.),
        ("jericho", 31.86, 35.46, 5000.),
        ("everest", 27.9881, 86.925, 16000.),
        ("sahara", 23., 12., 10000.),
        ("amazon", -3., -60., 10000.),
        ("antarctica", -88., 0., 10000.),
    ] {
        let mut p = Pose::new(h, -90.);
        p.site = Site {
            lat: lat.to_radians(),
            lon: lon.to_radians(),
            h,
        };
        let [e, n, u] = p.site.enu();
        p.sun = (u + e * 0.55 - n * 0.45).normalize();
        terrain.settle(p);
        let query = terrain.query(p.site).unwrap();
        let cut = terrain.visible.clone();
        let mut crc = crc32fast::Hasher::new();
        for &(key, pattern) in &cut {
            crc.update(&[key.face, key.level, pattern as u8]);
            crc.update(&key.x.to_le_bytes());
            crc.update(&key.y.to_le_bytes());
            for vertex in &terrain.tile(key).points {
                crc.update(bytemuck::bytes_of(&vertex.to_array()));
            }
        }
        let capture = |suffix: &str, mode: Mode| -> Result<u32, png::EncodingError> {
            renderer.draw(p, mode, terrain);
            screenshot(renderer, &format!("{name}-{suffix}"))?;
            Ok(crc32fast::hash(&renderer.pixels()))
        };
        // Keep the first frame after a long jump as a separate regression
        // sample. Compare imagery on a stationary cut from both directions.
        let base_mode = Mode {
            base_image: true,
            ..Default::default()
        };
        let arrival = capture("arrival", base_mode)?;
        let base = capture("base", base_mode)?;
        assert_eq!(arrival, base, "stationary first frame changed at {name}");
        let start = Instant::now();
        let mut first = None;
        let status = loop {
            renderer.draw(p, Mode::default(), terrain);
            renderer.finish_ms();
            let status = renderer.imagery().unwrap();
            if status.ready > 0 && first.is_none() {
                first = Some(start.elapsed().as_secs_f64() * 1000.)
            }
            if status.stable || status.failed > 0 || start.elapsed().as_secs_f64() > 10. {
                break status;
            }
        };
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        let hd = capture("hd", Mode::default())?;
        let back = capture("back", base_mode)?;
        assert_eq!(base, back, "base imagery changed after toggling at {name}");
        let mesh = capture(
            "mesh",
            Mode {
                wire: true,
                ..Default::default()
            },
        )?;
        assert_eq!(terrain.visible, cut);
        renderer.draw(
            p,
            Mode {
                coverage: true,
                ..Default::default()
            },
            terrain,
        );
        assert!(
            renderer
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[0] != 0)
        );
        writeln!(
            out,
            "{name},{lat},{lon},{h},{:.4},{:?},{},{},{:08x},{},{},{},{:.2},{elapsed:.2},{},{base:08x},{hd:08x},{mesh:08x},{arrival:08x}",
            query.height,
            query.cover,
            query.level,
            cut.len(),
            crc.finalize(),
            status.ready,
            status.wanted,
            status.failed,
            first.unwrap_or(0.),
            status.label
        )?;
        out.flush()?;
    }
    Ok(())
}

// Fixed ground transects, including a return to the first anchor after
// crossing several cube faces. Same renderer and poses for timing and video.
fn ground(
    renderer: &Renderer,
    terrain: &mut Surface,
    movie: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut out = io::stdout().lock();
    let mut log = BufWriter::new(File::create("runs/ground.csv")?);
    writeln!(
        log,
        "segment,frame,cpu_ms,gpu_ms,frame_ms,metal_bytes,level,cover"
    )?;
    for (name, lat, lon, yaw) in [
        ("rim", 0_f64, 0_f64, 0_f64),
        ("steppe", 47.4, 106.5, 40.),
        ("sahara", 23.2, 12.2, 335.),
        ("fuji", 35.3606, 138.7274, 160.),
        ("forest", -2.8, -60.2, 70.),
        ("ice", -88., 0., 20.),
        ("coast", 19.614, 110.951, 90.),
        ("return", 0., 0., 0.),
    ] {
        let mut p = preset(EARTH, 1);
        if lat != 0. {
            p.site = Site {
                lat: lat.to_radians(),
                lon: lon.to_radians(),
                h: 100.,
            };
            p.pitch = (-8_f64).to_radians();
            p.yaw = yaw.to_radians();
            let [east, north, up] = p.site.enu();
            p.sun = (east * 0.83 - north * 0.43 + up * 0.49).normalize();
        }
        terrain.settle(p);
        p.site.h = terrain.ground + 1.7;
        terrain.settle(p);
        p.site.h = terrain.ground + 1.7;
        terrain.reproject(p);
        let mut track = BufWriter::new(File::create(format!("runs/{name}.csv"))?);
        writeln!(track, "{HEADER}")?;
        for _ in 0..60 {
            renderer.draw(p, Mode::default(), terrain);
            renderer.finish_ms();
        }
        let mut first = 0;
        for i in 0..120 {
            let start = Instant::now();
            let t = i as f64 / 30.;
            let k = smooth(t / 1.6) - smooth((t - 2.) / 1.6);
            let mut q = p;
            if k > 0. {
                q.site = WGS84.site(p.site.ecef(WGS84) + p.camera()[0] * (k * 1.6));
                q.yaw += k * 18_f64.to_radians();
            }
            terrain.update(q);
            q.site.h = terrain.ground + 1.7;
            terrain.reproject(q);
            renderer.draw(q, Mode::default(), terrain);
            let cpu = start.elapsed().as_secs_f64() * 1000.;
            if movie {
                out.write_all(&renderer.pixels())?;
            } else {
                let gpu = renderer.finish_ms().ok_or("GPU timestamps unavailable")?;
                let frame = start.elapsed().as_secs_f64() * 1000.;
                writeln!(
                    log,
                    "{name},{i},{cpu:.5},{gpu:.5},{frame:.5},{},{},{:?}",
                    renderer.metal_bytes(),
                    terrain.level,
                    terrain.query(q.site).unwrap().cover
                )?;
                if i == 0 {
                    first = crc32fast::hash(&renderer.pixels());
                    screenshot(renderer, name)?;
                }
                if i == 119 {
                    let last = crc32fast::hash(&renderer.pixels());
                    assert_eq!(first, last, "{name} changed after return");
                    eprintln!(
                        "{name} {first:08x} -> {last:08x} L{} h={}",
                        terrain.level, q.site.h
                    );
                }
            }
            write_sample(&mut track, t, q, EARTH)?;
        }
    }
    Ok(())
}

// Replayable with the ordinary CSV reader, even after removing the
// enhancement. Export from a settled surface, with no Metal dependency.
fn export_pack(terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    let save = |name: &str| -> io::Result<_> {
        let mut file = BufWriter::new(File::create(format!("runs/{name}.csv"))?);
        writeln!(file, "{HEADER}")?;
        Ok(file)
    };
    for key in 1..=8 {
        let mut p = preset(EARTH, key);
        if matches!(key, 1 | 7) {
            terrain.settle(p);
            if terrain.level != 20 {
                return Err("missing summit survey".into());
            }
            p.site.h = terrain.ground + 1.7;
        }
        let mut file = save(&format!("preset-{key}"))?;
        for t in [0., 5.] {
            write_sample(&mut file, t, p, EARTH)?
        }
        file.flush()?;
    }
    let mut file = save("rim-walk")?;
    let sun = preset(EARTH, 7).sun;
    for i in 0..=(WALK_END * 4.) as usize {
        let t = i as f64 * 0.25;
        let mut p = rim_walk(t, sun);
        terrain.settle(p);
        p.site.h = terrain.ground + 1.7;
        write_sample(&mut file, t, p, EARTH)?;
    }
    file.flush()?;
    Ok(())
}

#[test]
fn stress_routes_hold_weather_and_return() {
    let scan = Track::tour("scan", EARTH).unwrap();
    for (name, duration) in SEGMENTS[6..]
        .iter()
        .filter(|(s, _)| !s.starts_with("wind-"))
    {
        let initial = pose_at(name, 0., &scan);
        for i in 0..=duration * 30 {
            let p = pose_at(name, i as f64 / 30., &scan);
            assert_eq!(p.photo, initial.photo);
            assert_eq!(p.sun, initial.sun);
            if *name == "hover" {
                assert_eq!(p, initial);
            }
        }
    }
    assert_eq!(pose_at("return", 0., &scan), pose_at("return", 4., &scan));
    assert!(pose_at("base", 0., &scan).site.h < 2000.);
    assert!(pose_at("base", 4., &scan).site.h > 2000.);
}

// Same rendering path as the viewer. Settle imagery before comparing bytes,
// so page publication cannot masquerade as a change of weather.
fn weather(renderer: &Renderer, terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    let mut csv = BufWriter::new(File::create("runs/weather-check.csv")?);
    writeln!(
        csv,
        "view,start_crc,paused_crc,advanced_crc,restored_crc,edge_opacity_mae"
    )?;
    let options = crate::earth::options();
    let mut cases = Vec::new();
    for name in ["weather", "sea"] {
        let p = Track::tour(name, EARTH)?.sample(0.);
        cases.push((name, p, p));
    }
    for (name, lat, lon) in [
        ("date-line", 0_f64, 180_f64),
        ("north", 90., 0.),
        ("south", -90., 0.),
        ("orbit-edge", 35.5, 143.533333),
    ] {
        let mut p = japan();
        let step = 0.1 / R;
        let polar = lat.abs() == 90.;
        p.site.lat = lat.to_radians() - if polar { step * lat.signum() } else { 0. };
        p.site.lon = lon.to_radians() - if polar { 0. } else { step };
        p.sun = p.site.enu()[2];
        let mut q = p;
        q.move_to(Site {
            lon: crate::planet::wrap(
                p.site.lon
                    + if polar {
                        std::f64::consts::PI
                    } else {
                        2. * step
                    },
            ),
            ..p.site
        });
        cases.push((name, p, q));
    }
    for (name, p, q) in cases {
        terrain.settle(p);
        let mode = |time, cut| Mode {
            time: Some(time),
            cut,
            probe: Probe::Opacity,
            ..Default::default()
        };
        let start = Instant::now();
        let t = 5_900_000_000.125;
        loop {
            renderer.draw(p, mode(t, 0), terrain);
            renderer.finish_ms();
            if renderer.imagery().unwrap().stable {
                break;
            }
            if start.elapsed().as_secs_f64() > 8. {
                return Err(format!("{name}: imagery did not settle").into());
            }
        }
        let draw = |pose, mode, terrain: &Surface| {
            renderer.draw(pose, mode, terrain);
            renderer.pixels()
        };
        let first = draw(p, mode(t, 1), terrain);
        let held = draw(p, mode(t, 1), terrain);
        let advanced = draw(p, mode(t + 180., 1), terrain);
        let _ = draw(p, mode(-5_600_000_000., 2), terrain);
        let restored = draw(p, mode(t, 3), terrain);
        terrain.settle(q);
        let adjacent = draw(q, mode(t, 4), terrain);
        let alpha = |a: &[u8], b: &[u8]| {
            let error: u64 = a
                .iter()
                .zip(b)
                .skip(3)
                .step_by(4)
                .map(|(x, y)| u64::from(x.abs_diff(*y)))
                .sum();
            error as f64 / (255. * f64::from(WIDTH * HEIGHT))
        };
        let edge = alpha(&first, &adjacent);
        let [a, b, c, d] = [&first, &held, &advanced, &restored].map(|v| crc32fast::hash(v));
        writeln!(csv, "{name},{a:08x},{b:08x},{c:08x},{d:08x},{edge:.9}")?;
        assert!(
            first == held && first == restored,
            "{name}: unstable pause or seek"
        );
        assert!(edge < 0.001, "{name}: discontinuous cloud opacity");
        if options.fixed_weather || options.legacy_weather || (!options.clouds && !options.water) {
            assert!(first == advanced, "{name}: frozen environment changed");
        } else if name == "sea" && options.water {
            assert!(first != advanced, "no wave motion");
        } else if name == "weather" && options.clouds {
            assert!(alpha(&first, &advanced) > 0.01, "no cloud motion");
        }
    }
    if options.clouds && !options.fixed_weather && !options.legacy_weather {
        advection(renderer, terrain)?;
    }
    Ok(())
}

// Compare a fixed camera and one following the expected mass displacement.
// SkipReconstruction exposes the sun shadow on the sea without foreground
// cloud radiance. Both draws keep the same weather, sun and projection.
fn advection(renderer: &Renderer, terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    use crate::weather::{SEED, Weather};
    let mut p = Track::tour("sea", EARTH)?.sample(0.);
    p.site.h = 15000.;
    p.pitch = -std::f64::consts::FRAC_PI_2;
    p.sun = p.site.enu()[2];
    terrain.settle(p);
    let elapsed = 24.;
    let shift = Weather::at(elapsed, SEED).drift - Weather::at(0., SEED).drift;
    let mut moved = p;
    moved.site.lat += (shift.y + 0.34 * shift.w) / R;
    moved.site.lon += (shift.x + 0.34 * shift.z) / (R * p.site.lat.cos());
    let mut csv = BufWriter::new(File::create("runs/advection.csv")?);
    writeln!(csv, "component,stationary_mae,following_mae")?;
    for (name, probe, channel) in [
        ("cloud", Probe::Opacity, 3),
        ("shadow", Probe::SkipReconstruction, 0),
    ] {
        let draw = |pose, time| {
            renderer.draw(
                pose,
                Mode {
                    time: Some(time),
                    probe,
                    ..Default::default()
                },
                terrain,
            );
            renderer.pixels()
        };
        let first = draw(p, 0.);
        let difference = |pose| {
            let other = draw(pose, elapsed);
            first
                .iter()
                .zip(other)
                .skip(channel)
                .step_by(4)
                .map(|(x, y)| u64::from(x.abs_diff(y)))
                .sum::<u64>() as f64
                / f64::from(WIDTH * HEIGHT)
        };
        let stationary = difference(p);
        // Both nadir views are entirely over water and use the same cut.
        let following = difference(moved);
        writeln!(csv, "{name},{stationary:.6},{following:.6}")?;
        if name == "cloud" || crate::earth::options().water {
            assert!(
                following < stationary,
                "{name}: unexpected wind displacement"
            );
        }
    }
    Ok(())
}
