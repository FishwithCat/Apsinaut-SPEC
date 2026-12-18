//! Fixed-time, uncompressed output to a pipe. No wall clock or codec
//! backpressure enters the flight simulation. Record pre-encode differences.
use crate::{flight::*, geo::*, planet::BodyDefinition, render::*, surface::Surface};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

pub fn run(
    body: BodyDefinition,
    name: &str,
    detail: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let track = if matches!(name, "flight" | "compare") {
        None
    } else {
        Some(Track::tour(name, body)?)
    };
    let mut app = simulation(body, track, detail);
    let renderer = pollster::block_on(Renderer::new(None, false));
    let mut out = io::stdout().lock();
    let paired = name == "compare";
    let prefix = if paired {
        format!("{}-{name}", body.name())
    } else {
        name.to_owned()
    };
    let mut track = BufWriter::new(File::create(format!("runs/{prefix}-track.csv"))?);
    writeln!(track, "{HEADER}")?;
    let mut metrics = BufWriter::new(File::create(format!("runs/{prefix}-frames.csv"))?);
    writeln!(
        metrics,
        "frame,seconds,height_m,mean_rgb,delta_rgb,agl_m,yaw_rad,pitch_rad"
    )?;
    let mut previous: Option<Vec<u8>> = None;
    let duration = if paired {
        COMPARE_END
    } else {
        app.world().resource::<Flight>().duration()
    };
    let count = (duration * 30.).round() as u32;
    for frame in 0..count {
        let t = f64::from(frame) / 30.;
        let p = if paired {
            let (mut pose, agl) = compare(t, body);
            let mut surface = app.world_mut().non_send_resource_mut::<Surface>();
            surface.settle(pose);
            pose.site.h = surface.ground + agl;
            surface.reproject(pose);
            pose
        } else {
            let dt = t - app.world().resource::<Flight>().time;
            app.world_mut().resource_mut::<Input>().dt = dt;
            app.update();
            app.world().resource::<Flight>().pose
        };
        if paired {
            write_sample(&mut track, t, p, body)?;
        } else {
            app.world().resource::<Flight>().write(&mut track, t)?;
        }
        let terrain = app.world().non_send_resource::<Surface>();
        let flight = app.world().resource::<Flight>();
        renderer.draw(
            p,
            Mode {
                time: Some(flight.clock.seconds),
                cut: flight.cut,
                ..Mode::default()
            },
            terrain,
        );
        let pixels = renderer.pixels();
        let mut sum = 0u64;
        let mut delta = 0u64;
        let last = previous.as_ref().unwrap_or(&pixels);
        for (a, b) in pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(last.as_chunks::<4>().0)
        {
            for i in 0..3 {
                sum += u64::from(a[i]);
                delta += u64::from(a[i].abs_diff(b[i]));
            }
        }
        let n = f64::from(WIDTH * HEIGHT * 3);
        writeln!(
            metrics,
            "{frame},{t:.6},{:.6},{:.6},{:.6},{:.6},{:.9},{:.9}",
            p.site.h,
            sum as f64 / n,
            delta as f64 / n,
            p.site.h - terrain.ground,
            p.yaw,
            p.pitch
        )?;
        if name == "flight" && t > 115.1 && delta != 0 {
            return Err(format!("stationary image changed at {t}").into());
        }
        out.write_all(&pixels)?;
        previous = Some(pixels);
    }
    out.flush()?;
    metrics.flush()?;
    track.flush()?;
    eprintln!("{name} {count} frames");
    Ok(())
}
