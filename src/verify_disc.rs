//! Full-disc checks, independent of the partial horizon used near the ground.
use crate::{bodies::*, geo::*, render::*, surface::Surface, verify::screenshot};
use bevy_math::{DVec2, DVec3};

type Outline = Vec<[f64; 2]>;

fn mesh_outline(terrain: &Surface, p: Pose) -> Outline {
    let mut spans = vec![[f64::INFINITY, f64::NEG_INFINITY]; WIDTH as usize];
    for &(key, mask) in &terrain.visible {
        let xy: Vec<_> = terrain
            .tile(key)
            .points
            .iter()
            .map(|&v| p.project(terrain.body.shape, v).unwrap())
            .collect();
        for &[i, j, k] in terrain.patterns[mask].as_chunks::<3>().0 {
            for (i, j) in [(i, j), (j, k), (k, i)] {
                let (mut a, mut b) = (xy[i as usize], xy[j as usize]);
                if a.x > b.x {
                    std::mem::swap(&mut a, &mut b);
                }
                if b.x == a.x {
                    continue;
                }
                let start = (a.x - 0.5).ceil() as usize;
                let end = (b.x - 0.5).floor() as usize;
                for (x, edge) in spans.iter_mut().enumerate().take(end + 1).skip(start) {
                    let y = a.y + (b.y - a.y) * (x as f64 + 0.5 - a.x) / (b.x - a.x);

                    edge[0] = edge[0].min(y);
                    edge[1] = edge[1].max(y);
                }
            }
        }
    }
    spans
}

/// For each column solve the tangent cone in scaled ECEF space. With
/// v = center + y*down, tangency is (eye.v)^2 = (eye.eye - r²) v.v.
fn cone(p: Pose, shape: Ellipsoid, radius: f64) -> Outline {
    let axes = DVec3::new(shape.a, shape.a, shape.b);
    let o = p.site.ecef(shape) / axes;
    let [right, up, forward] = p.camera();
    let down = -up / axes;
    let form = |a: DVec3, b: DVec3| {
        o.dot(a) * o.dot(b) - (o.length_squared() - radius * radius) * a.dot(b)
    };
    (0..WIDTH)
        .map(|x| {
            let center = (forward + right * ((x as f64 + 0.5 - CENTER.x) / p.focal())) / axes;
            let (a, b, c) = (form(down, down), form(center, down), form(center, center));
            let d = b * b - a * c;
            if d < 0. {
                [f64::INFINITY, f64::NEG_INFINITY]
            } else {
                [d.sqrt(), -d.sqrt()].map(|s| CENTER.y + p.focal() * (s - b) / a)
            }
        })
        .collect()
}

fn silhouette(outline: &Outline, pixels: &[u8], channel: usize) -> f64 {
    let mut worst = 0_f64;
    let mut empty = 0;
    for x in 0..WIDTH {
        let [top, bottom] = outline[x as usize];
        let on = |y: u32| pixels[4 * (y * WIDTH + x) as usize + channel] > 127;
        let mut rows = (0..HEIGHT).filter(|&y| on(y));
        let first = rows.next();
        if top > bottom {
            assert!(first.is_none(), "unexpected coverage at x={x}");
            empty += 1;
            continue;
        }

        assert!(top > 0. && bottom < HEIGHT as f64 && top <= bottom);
        let Some(first) = first else {
            assert!(
                (top - 0.5).ceil() + 0.5 > bottom,
                "missing column {x}: {top}..{bottom}"
            );
            continue;
        };
        let end = rows.next_back().unwrap_or(first) + 1;
        assert!((first..end).all(on), "hole in column {x}");
        worst = worst
            .max((first as f64 - top).abs())
            .max((end as f64 - bottom).abs());
    }
    assert!(empty > 0 && empty < WIDTH);
    worst
}

pub fn run(renderer: &Renderer, terrain: &mut Surface) -> Result<(), Box<dyn std::error::Error>> {
    let body = terrain.body;
    let mut report = std::io::BufWriter::new(std::fs::File::create("runs/disc.csv")?);
    use std::io::Write;
    writeln!(
        report,
        "body,height_m,limb_px,mesh_px,composite_px,atmosphere_px,target_px,cloud_pixels,halo_pixels"
    )?;
    for h in [36e6, 50e6] {
        let mut p = crate::routes::preset(body, 4);
        p.site = Site {
            lat: 28_f64.to_radians(),
            lon: 105_f64.to_radians(),
            h,
        };
        p.pitch = -std::f64::consts::FRAC_PI_2;
        p.yaw = 0.24;
        p.sun = p.site.enu()[2];
        terrain.settle(p);
        renderer.draw(
            p,
            Mode {
                mask: true,
                ..Default::default()
            },
            terrain,
        );
        let mask = renderer.pixels();
        let limb = silhouette(&cone(p, body.shape, 1.), &mask, 0);
        println!("{} h={h} full disc max_error={limb:.6}px", body.name());
        assert!(limb <= 1.);
        assert!(terrain.pick(p, DVec2::splat(0.5)).is_none());
        renderer.draw(p, Mode::default(), terrain);
        screenshot(renderer, &format!("globe-{}", h as u32 / 1000))?;
        let color = renderer.pixels();
        if body != EARTH {
            continue;
        }
        earth_disc(renderer, terrain, p, &mask, &color, limb, &mut report)?;
    }
    report.flush()?;
    Ok(())
}

fn earth_disc(
    renderer: &Renderer,
    terrain: &Surface,
    p: Pose,
    mask: &[u8],
    color: &[u8],
    limb: f64,
    out: &mut impl std::io::Write,
) -> Result<(), Box<dyn std::error::Error>> {
    let body = terrain.body;
    let shape = body.shape;
    let atmosphere = body.environment.atmosphere.unwrap();
    let top = 1. + atmosphere.top * 1000. / shape.a;
    // Exercise off-axis terrain and sea, including rays >4 radii long.
    let mut worst = 0_f64;
    let mut air = 0.;
    let terrain_edges = mesh_outline(terrain, p);
    let mut combined = cone(p, shape, 1.);
    for (edge, mesh) in combined.iter_mut().zip(&terrain_edges) {
        edge[0] = edge[0].min(mesh[0]);
        edge[1] = edge[1].max(mesh[1]);
    }
    let mut final_error = 0.;
    for offset in [
        DVec2::new(-41.21, -27.34),
        DVec2::new(89.33, 17.11),
        DVec2::new(-54.26, 93.37),
    ] {
        let pixel = CENTER + offset + DVec2::splat(0.5);
        let site = terrain.pick(p, pixel).expect("missed target");
        let point = site.ecef(shape);
        let expected = p.project(shape, point).unwrap();
        assert!(expected.distance(pixel) < 1e-6);
        renderer.draw(
            p,
            Mode {
                disc_probe: Some(point),
                ..Default::default()
            },
            terrain,
        );
        let probe = renderer.pixels();
        let nearest = probe
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, rgba)| rgba[2] > 127)
            .map(|(i, _)| {
                let x = i as u32 % WIDTH;
                let y = i as u32 / WIDTH;
                expected.distance(DVec2::new(x as f64 + 0.5, y as f64 + 0.5))
            })
            .reduce(f64::min)
            .expect("anchor missing from GPU reconstruction");
        worst = worst.max(nearest);
        air = silhouette(&cone(p, shape, top), &probe, 1);
        final_error = silhouette(&combined, &probe, 0);
        // Composited relief can extend beyond the sea, never leave a gap.
        assert!(
            mask.as_chunks::<4>()
                .0
                .iter()
                .zip(probe.as_chunks::<4>().0.iter())
                .all(|(a, b)| a[0] <= b[0])
        );
    }
    renderer.draw(
        p,
        Mode {
            coverage: true,
            ..Default::default()
        },
        terrain,
    );
    let mesh = renderer.pixels();
    let mesh_error = silhouette(&terrain_edges, &mesh, 0);
    let mut clear = p;
    clear.photo.clear = true;
    renderer.draw(clear, Mode::default(), terrain);
    let sky = renderer.pixels();
    let mut clouds = 0;
    let mut halo = 0;
    let mut blue_rim = 0;
    for ((a, b), m) in color
        .as_chunks::<4>()
        .0
        .iter()
        .zip(sky.as_chunks::<4>().0.iter())
        .zip(mask.as_chunks::<4>().0.iter())
    {
        if m[0] > 127 {
            clouds += usize::from(a[0].abs_diff(b[0]) > 8);
        } else {
            halo += usize::from(b[2] > 12);
            // A geometrically correct shell can still have a barely visible
            // limb. Check the sunlit rim in the normal composite as well.
            blue_rim += usize::from(a[2] > 190 && a[2].saturating_sub(a[0]) > 40);
        }
    }
    println!(
        "mesh={mesh_error:.6}px composite={final_error:.6}px atmosphere={air:.6}px anchor={worst:.6}px cloud={clouds} halo={halo} blue_rim={blue_rim}"
    );
    assert!(blue_rim > halo / 5, "dim full-disc limb at {} m", p.site.h);
    writeln!(
        out,
        "{},{},{limb:.6},{mesh_error:.6},{final_error:.6},{air:.6},{worst:.6},{clouds},{halo}",
        body.name(),
        p.site.h
    )?;
    assert!(
        air <= 1.
            && final_error <= 1.
            && worst <= 1.
            && mesh_error <= 1.
            && clouds > 500
            && halo > 100
    );
    Ok(())
}

/// Exercise the viewer's own globe, drag, pick and lock path. Capture
/// at fixed simulation times; never wait for terrain in the flight system.
pub fn landing(
    renderer: &Renderer,
    detail: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::flight::{Flight, HEADER, Input, simulation, write_sample};
    use std::io::Write;
    let mut app = simulation(EARTH, None, detail);
    app.world_mut().resource_mut::<Flight>().globe();
    app.world_mut().resource_mut::<Input>().dt = 1. / 30.;
    let mut log = std::io::BufWriter::new(std::fs::File::create("runs/landing.csv")?);
    writeln!(log, "{HEADER}")?;
    let mut anchor = None;
    let mut worst = 0_f64;
    let mut levels = std::collections::BTreeSet::new();
    for i in 0..=510 {
        if (16..=75).contains(&i) {
            let cursor = |j: i32| CENTER + DVec2::new(-90. + 3. * (j - 15) as f64, 0.);
            let mut f = app.world_mut().resource_mut::<Flight>();
            f.drag(cursor(i - 1), cursor(i));
            f.pose.sun = f.pose.site.enu()[2];
        }
        if i == 90 {
            let pose = app.world().resource::<Flight>().pose;
            let surface = app.world().non_send_resource::<Surface>();
            let inland = Site {
                lat: 39_f64.to_radians(),
                lon: 112_f64.to_radians(),
                h: 0.,
            };
            let pixel = pose.project(WGS84, inland.ecef(WGS84)).unwrap();
            let site = surface.pick(pose, pixel).expect("mainland pick");
            assert!(site.enu()[2].dot(inland.enu()[2]) > 0.9999);
            anchor = Some(site);
            app.world_mut().resource_mut::<Flight>().lock(site, true);
        }
        app.update();
        let f = app.world().resource::<Flight>();
        let p = f.pose;
        let surface = app.world().non_send_resource::<Surface>();
        if let Some(site) = anchor {
            let sample = surface.query(site).unwrap();
            let point = Site {
                h: sample.height,
                ..site
            }
            .ecef(WGS84);
            let xy = p.project(WGS84, point).expect("target behind camera");
            assert!((xy - CENTER).abs().cmplt(CENTER).all());
            if i >= 115 {
                worst = worst.max(xy.distance(CENTER));
                levels.insert(sample.level);
            }
            assert!(p.site.h >= surface.ground + 1.7);
        }
        write_sample(&mut log, i as f64 / 30., p, EARTH)?;
        if matches!(i, 0 | 89 | 115 | 214 | 305 | 450 | 510) {
            renderer.draw(p, Mode::default(), surface);
            screenshot(renderer, &format!("landing-{i}"))?;
        }
    }
    log.flush()?;
    let f = app.world().resource::<Flight>();
    let site = anchor.unwrap();
    let offset = Site { h: 0., ..site }.ecef(WGS84).distance(
        Site {
            h: 0.,
            ..f.pose.site
        }
        .ecef(WGS84),
    );
    let agl = f.pose.site.h - f.ground;
    println!(
        "Hawaii to Asia lat={:.7} lon={:.7} h={:.3}m AGL={agl:.3}m levels={levels:?} lock_error={worst:.7}px drift={offset:.6}m",
        site.lat.to_degrees(),
        site.lon.to_degrees(),
        f.pose.site.h
    );
    assert!(levels.len() > 1 && levels.last().is_some_and(|&l| l >= 6) && f.ground > 0.);
    assert!(worst <= 1. && offset < 0.1 && (agl - 1.7).abs() < 1e-6);
    app.world_mut().resource_mut::<Flight>().level_view();
    app.update();
    let f = app.world().resource::<Flight>();
    assert!(
        f.target.is_none() && f.pose.pitch == 0. && (f.pose.site.h - f.ground - 1.7).abs() < 1e-6
    );
    renderer.draw(
        f.pose,
        Mode::default(),
        app.world().non_send_resource::<Surface>(),
    );
    screenshot(renderer, "landing-level")?;
    Ok(())
}
