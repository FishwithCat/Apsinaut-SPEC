use crate::{flight::*, geo::*, render::*, surface::Surface};
use std::{
    fs::File,
    io::{BufWriter, Write},
    time::Instant,
};

struct Sample {
    t: f64,
    h: f64,
    cpu: f64,
    gpu: Option<f64>,
    frame: f64,
    ground: f64,
    level: u8,
    drawn: usize,
    pending: usize,
}

fn summary(mut values: Vec<f64>) -> String {
    if values.is_empty() {
        return "n/a".into();
    }
    values.sort_unstable_by(f64::total_cmp);
    let p = |q: usize| values[(q * values.len()).div_ceil(100) - 1];
    format!("{:.3}/{:.3}/{:.3}", p(50), p(95), p(99))
}

// Darwin rusage_info_v0 consists of the 16-byte UUID and ten u64
// counters. Sample after GPU completion, never add Metal to footprint.
fn memory() -> (u64, u64, i32) {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, info: *mut [u64; 12]) -> i32;
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            value: *mut i32,
            size: *mut usize,
            new: *const u8,
            len: usize,
        ) -> i32;
    }
    let mut info = [0u64; 12];
    let mut pressure = -1;
    let mut len = size_of::<i32>();
    // SAFETY: aligned stack buffers sized for flavor zero and an int sysctl.
    unsafe {
        assert_eq!(proc_pid_rusage(std::process::id() as i32, 0, &mut info), 0);
        sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            &mut pressure,
            &mut len,
            std::ptr::null(),
            0,
        );
    }
    (info[8], info[9], pressure)
}

pub fn run(name: &str, detail: Option<&std::path::Path>) -> std::io::Result<()> {
    let start = Instant::now();
    let empty = name == "empty";
    let rounds = if name == "soak" { 8 } else { 1 };
    let mut app = simulation(WGS84, None, detail);
    let initial = app.world().resource::<Flight>().pose;
    let renderer = pollster::block_on(Renderer::new(None, true));
    let mode = Mode {
        empty,
        ..Default::default()
    };
    for i in 0..120 {
        renderer.draw(
            WGS84,
            initial,
            mode,
            app.world().non_send_resource::<Surface>(),
        );
        renderer.finish_ms();
        if i == 0 {
            println!(
                "{name} launch to first completion {:.2} ms",
                start.elapsed().as_secs_f64() * 1000.
            );
        }
    }
    let mut rows = Vec::with_capacity(300000);
    let mut recording = BufWriter::new(File::create(format!("runs/{name}-track.csv"))?);
    writeln!(recording, "{HEADER}")?;
    let clock = Instant::now();
    let mut resources = BufWriter::new(File::create(format!("runs/{name}-memory.csv"))?);
    writeln!(
        resources,
        "seconds,resident_bytes,footprint_bytes,metal_bytes,cache_groups,pending,pressure"
    )?;
    let mut next_sample = 0.;
    let mut start_index = 0;
    let mut lap = 0;
    let mut prev = 0.;
    loop {
        let begin = Instant::now();
        let t = if rows.is_empty() {
            0.
        } else {
            clock.elapsed().as_secs_f64().min(END * (lap + 1) as f64)
        };
        app.world_mut().resource_mut::<Input>().dt = t - prev;
        if t == END * (lap + 1) as f64 {
            app.world_mut().resource_mut::<Input>().dt =
                END - app.world().resource::<Flight>().time;
        }
        prev = t;
        app.update();
        let pose = app.world().resource::<Flight>().pose;
        let terrain = app.world().non_send_resource::<Surface>();
        assert!(pose.site.h - terrain.ground >= 1.7 - 1e-6);
        renderer.draw(
            WGS84,
            pose,
            mode,
            app.world().non_send_resource::<Surface>(),
        );
        let cpu = begin.elapsed().as_secs_f64() * 1000.;
        let gpu = renderer.finish_ms();
        write_sample(&mut recording, t, pose)?;
        let frame = begin.elapsed().as_secs_f64() * 1000.;
        rows.push(Sample {
            t,
            h: pose.site.h,
            cpu,
            gpu,
            frame,
            ground: terrain.ground,
            level: terrain.level,
            drawn: terrain.visible.len(),
            pending: terrain.pending(),
        });
        if t >= next_sample {
            let (rss, footprint, pressure) = memory();
            writeln!(
                resources,
                "{t:.4},{rss},{footprint},{},{},{},{pressure}",
                renderer.metal_bytes(),
                terrain.cached(),
                terrain.pending()
            )?;
            resources.flush()?;
            next_sample += 1.;
        }
        if t >= END * (lap + 1) as f64 {
            let cycle = &rows[start_index..];
            let offset = pose.site.ecef(WGS84).distance(initial.site.ecef(WGS84));
            println!(
                "{name} {:.4}s, {} frames, max h {:.3} m, closure {:.6} m",
                clock.elapsed().as_secs_f64(),
                cycle.len(),
                cycle.iter().map(|s| s.h).fold(0., f64::max),
                offset
            );
            assert!(offset < 0.1 && cycle.iter().any(|s| s.h == 400000.));
            println!(
                "lap {} frame {} ms, slow {}",
                lap + 1,
                summary(cycle.iter().map(|s| s.frame).collect()),
                cycle.iter().filter(|s| s.frame > 50.).count()
            );
            lap += 1;
            if lap == rounds {
                break;
            }
            start_index = rows.len();
            let mut flight = app.world_mut().resource_mut::<Flight>();
            flight.time = 0.;
            flight.playing = true;
        }
    }
    recording.flush()?;
    let mut out = BufWriter::new(File::create(format!("runs/{name}.csv"))?);
    writeln!(
        out,
        "seconds,height_m,cpu_ms,gpu_ms,frame_ms,ground_m,level,drawn,pending"
    )?;
    for s in &rows {
        writeln!(
            out,
            "{:.9},{:.6},{:.6},{},{:.6},{:.6},{},{},{}",
            s.t,
            s.h,
            s.cpu,
            s.gpu.map(|v| format!("{v:.6}")).unwrap_or_default(),
            s.frame,
            s.ground,
            s.level,
            s.drawn,
            s.pending
        )?;
    }
    out.flush()?;
    println!("phase n CPU GPU frame (P50/P95/P99 ms) >50ms");
    for (name, a, b) in [
        ("ground", 0., 15.),
        ("up", 15., 55.),
        ("cloud", 0., 121.),
        ("orbit", 55., 75.),
        ("down", 75., 115.),
        ("rest", 115., 121.),
        ("all", 0., 121.),
    ] {
        let phase = rows.iter().filter(|s| {
            let t = if s.t > 0. && s.t % END == 0. {
                END
            } else {
                s.t % END
            };
            t >= a && t < b && (name != "cloud" || (2000.0..=4000.0).contains(&s.h))
        });
        println!(
            "{name} {} {} {} {} {}",
            phase.clone().count(),
            summary(phase.clone().map(|s| s.cpu).collect()),
            summary(phase.clone().filter_map(|s| s.gpu).collect()),
            summary(phase.clone().map(|s| s.frame).collect()),
            phase.filter(|s| s.frame > 50.).count()
        );
    }
    Ok(())
}
