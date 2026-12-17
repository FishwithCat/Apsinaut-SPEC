//! Fixed-time, uncompressed output to a pipe. No wall clock or codec
//! backpressure enters the flight simulation. Record pre-encode differences.
use crate::{flight::*, geo::*, render::*, surface::Surface};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

pub fn run(name: &str, detail: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let track = if name == "flight" {
        None
    } else {
        Some(Track::tour(name)?)
    };
    let mut app = simulation(WGS84, track, detail);
    let renderer = pollster::block_on(Renderer::new(None, false));
    let mut out = io::stdout().lock();
    let mut metrics = BufWriter::new(File::create(format!("runs/{name}-frames.csv"))?);
    writeln!(metrics, "frame,seconds,height_m,mean_rgb,delta_rgb")?;
    let mut previous: Option<Vec<u8>> = None;
    let count = (app.world().resource::<Flight>().duration() * 30.).round() as u32;
    for frame in 0..count {
        let t = f64::from(frame) / 30.;
        let dt = t - app.world().resource::<Flight>().time;
        app.world_mut().resource_mut::<Input>().dt = dt;
        app.update();
        let p = app.world().resource::<Flight>().pose;
        let terrain = app.world().non_send_resource::<Surface>();
        renderer.draw(WGS84, p, Mode::default(), terrain);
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
            "{frame},{t:.6},{:.6},{:.6},{:.6}",
            p.site.h,
            sum as f64 / n,
            delta as f64 / n
        )?;
        if name == "flight" && t > 115.1 && delta != 0 {
            return Err(format!("stationary image changed at {t}").into());
        }
        out.write_all(&pixels)?;
        previous = Some(pixels);
    }
    out.flush()?;
    metrics.flush()?;
    eprintln!("{name} {count} frames");
    Ok(())
}
