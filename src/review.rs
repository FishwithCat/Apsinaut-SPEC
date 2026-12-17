//! Reproducible real-time and offline comparisons at identical 30 Hz poses.
use crate::{bodies::*, flight::*, geo::*, render::*, surface::Surface, verify::screenshot};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
    time::Instant,
};

const SEGMENTS: [(&str, usize); 6] = [
    ("A1", 8),
    ("A2", 8),
    ("up", 10),
    ("down", 5),
    ("O1", 3),
    ("scan", 20),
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
        "O1" => preset(EARTH, 4),
        "scan" => scan.sample(t),
        _ => unreachable!(),
    }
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
        terrain.settle(p);
        if renderer.reference {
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
    Ok(())
}

fn opacity(renderer: &Renderer, p: Pose, terrain: &Surface, probe: Probe) -> Vec<u8> {
    renderer.draw(p, mode(probe), terrain);
    renderer
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| c[3])
        .collect()
}

pub fn run(name: &str, detail: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    if !matches!(
        name,
        "bench" | "movie" | "errors" | "views" | "ablate" | "reference"
    ) {
        return Err("unknown review mode".into());
    }
    let mut terrain = Surface::new(EARTH, detail);
    let mut renderer = pollster::block_on(Renderer::new(None, name == "bench"));
    renderer.reference = name == "reference";
    if matches!(name, "views" | "ablate" | "reference") {
        return Ok(views(&renderer, &mut terrain, name == "ablate")?);
    }
    let reference = (name == "errors").then(|| {
        let mut r = pollster::block_on(Renderer::new(None, false));
        r.reference = true;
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
            "errors" => "segment,frame,opacity,reference,mae,delta_error",
            _ => "segment,frame,crc32",
        }
    )?;
    for (segment, duration) in SEGMENTS {
        let initial = pose_at(segment, 0., &scan);
        terrain.settle(initial);
        let mut track = BufWriter::new(File::create(format!("runs/{segment}.csv"))?);
        writeln!(track, "{HEADER}")?;
        for _ in 0..if name == "bench" { 60 } else { 1 } {
            renderer.draw(initial, Mode::default(), &terrain);
            renderer.finish_ms();
        }
        let mut previous = vec![
            0_i16;
            if reference.is_some() {
                (WIDTH * HEIGHT) as usize
            } else {
                0
            }
        ];
        for i in 0..duration * 30 {
            let begin = Instant::now();
            let t = i as f64 / 30.;
            let mut p = pose_at(segment, t, &scan);
            terrain.update(p);
            if matches!(segment, "up" | "down") {
                place(
                    &mut p,
                    terrain.ground,
                    if segment == "up" { 22. + t } else { 94. + t },
                );
                terrain.reproject(p);
            }
            if let Some(r) = &reference {
                let a = opacity(&renderer, p, &terrain, Probe::Opacity);
                let b = opacity(r, p, &terrain, Probe::Reference);
                let (mut total, mut target, mut error, mut delta) = (0u64, 0u64, 0u64, 0u64);
                for ((x, y), last) in a.into_iter().zip(b).zip(&mut previous) {
                    let err = i16::from(x) - i16::from(y);
                    total += u64::from(x);
                    target += u64::from(y);
                    error += u64::from(err.unsigned_abs());
                    if i > 0 {
                        delta += u64::from(err.abs_diff(*last));
                    }
                    *last = err;
                }
                let [a, b, e, d] = [total, target, error, delta]
                    .map(|x| x as f64 / (255. * f64::from(WIDTH * HEIGHT)));
                writeln!(csv, "{segment},{i},{a:.8},{b:.8},{e:.8},{d:.8}")?;
            } else {
                renderer.draw(p, Mode::default(), &terrain);
                if name == "bench" {
                    let cpu = begin.elapsed().as_secs_f64() * 1000.;
                    let [gpu, cloud, fused] = renderer
                        .finish_passes()
                        .ok_or("GPU timestamps unavailable")?;
                    let frame = begin.elapsed().as_secs_f64() * 1000.;
                    renderer.draw(p, mode(Probe::SkipReconstruction), &terrain);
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
            write_sample(&mut track, t, p, EARTH)?;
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
