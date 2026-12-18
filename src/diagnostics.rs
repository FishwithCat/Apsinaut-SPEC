//! Read-only diagnostics against the same balanced cut as the renderer.
use crate::{bodies::*, flight::*, geo::*, render::*, surface::Surface, verify::screenshot};
use std::{
    fs::File,
    io::{BufWriter, Write},
};

fn elevation(surface: &Surface, site: Site, level: u8) -> &'static str {
    let (lat, lon) = (site.lat.to_degrees(), site.lon.to_degrees());
    if let Some(region) = surface.region()
        && region.margin(site) > 0.
    {
        return if region.margin(site) >= region.fade {
            "GLO-30 DSM 1arcsec HIM1"
        } else {
            "GLO-30 / ETOPO blend HIM1"
        };
    }
    if !crate::earth::options().regional {
        return "ETOPO 60arcsec ~1850m";
    }
    if (lat - 19.55).abs() < 0.95 && (lon + 155.45).abs() < 1.05 {
        let [e, n, _] = ORIGIN.enu();
        let v = site.ecef(WGS84) - ORIGIN.ecef(WGS84);
        if v.dot(e).abs() < 1800. && v.dot(n).abs() < 1800. && level >= 9 {
            return "3DEP 0.25m";
        }
        return "GLO-30 30m / ETOPO blend";
    }
    "ETOPO 60arcsec ~1850m"
}

pub fn inspect(surface: &Surface, renderer: &Renderer, p: Pose, pixel: bevy_math::DVec2) {
    for (label, site) in [("camera", Some(p.site)), ("cursor", surface.pick(p, pixel))] {
        let Some(site) = site else {
            eprintln!("{label} sky");
            continue;
        };
        let Some(q) = surface.query(site) else {
            eprintln!("{label} missing");
            continue;
        };
        let earth = surface.body == EARTH;
        let source = if earth {
            elevation(surface, site, q.level)
        } else {
            "procedural"
        };
        let msl = if earth {
            format!("{:.2}", site.h - crate::earth::undulation(site))
        } else {
            "n/a".into()
        };
        let image = renderer
            .image_at(site)
            .unwrap_or_else(|| "procedural".into());
        let range = p.site.ecef(surface.body.shape).distance(
            Site {
                h: q.height,
                ..site
            }
            .ecef(surface.body.shape),
        );
        eprintln!(
            "{label} lat={:.6} lon={:.6} ellipsoid={:.2}m approx_EGM2008={msl}m AGL={:.2}m surface={:.2}m source={source} v{} request=L{} actual={:?} stitch={:04b} error={:.2}m projected={:.3}px {:?} image={image}",
            site.lat.to_degrees(),
            site.lon.to_degrees(),
            site.h,
            site.h - q.height,
            q.height,
            q.layer.version,
            surface.requested_level(p, &q),
            q.key,
            q.stitch,
            q.error,
            p.focal() * q.error / range.max(1.),
            q.status
        );
    }
}

fn summit() -> Site {
    Site {
        lat: 27.988_f64.to_radians(),
        lon: 86.925_f64.to_radians(),
        h: 7974.,
    }
}
pub(crate) fn mountain(t: f64) -> Pose {
    let target = summit();
    // Local east, north and ellipsoidal height. Reverse the exact curve.
    let t = t.min(20. - t).clamp(0., 10.);
    let keys = [
        (-5500., -11500., 6800.),
        (-2600., -5600., 7700.),
        (-8200., -600., 7974.),
        (-7000., -9000., 12000.),
        (-17000., -23000., 30000.),
        (0., 0., 400000.),
    ];
    let i = ((t / 2.) as usize).min(keys.len() - 2);
    let u = smooth(t / 2. - i as f64);
    let mix = |a: f64, b: f64| a + (b - a) * u;
    let [(x, y, h), (a, b, c)] = [keys[i], keys[i + 1]];
    let [east, north, up] = target.enu();
    let mut site = WGS84.site(target.ecef(WGS84) + east * mix(x, a) + north * mix(y, b));
    site.h = mix(h, c);
    let v = target.ecef(WGS84) - site.ecef(WGS84);
    let [e, n, z] = site.enu();
    let heading = if mix(x, a).hypot(mix(y, b)) < 1e-5 {
        east * 17. + north * 23.
    } else {
        v
    };
    Pose {
        site,
        yaw: heading.dot(e).atan2(heading.dot(n)),
        pitch: v.dot(z).atan2(v.dot(e).hypot(v.dot(n))),
        photo: Photo::default(),
        sun: (east * 0.82 - north * 0.42 + up * 0.32).normalize(),
    }
}

/// Same solar arc for every observer, measured at the summit. The camera
/// faces the ridge in the valley and the eastern limb above the peak.
pub(crate) fn dawn(segment: &str, t: f64) -> Pose {
    let target = summit();
    let [east, _, up] = target.enu();
    let (s, c) = (4. * t - 6.).to_radians().sin_cos();
    let mut p = mountain(0.);
    p.sun = east * c + up * s;
    if segment != "valley" {
        p.site = target;
        p.site.h = match segment {
            "peak" => 9000.,
            "10km" => 10000.,
            "30km" => 30000.,
            "100km" => 100000.,
            "400km" => 400000.,
            "disc" => 36e6,
            _ => unreachable!(),
        };
        p.yaw = std::f64::consts::FRAC_PI_2;
        p.pitch = if segment == "disc" {
            -std::f64::consts::FRAC_PI_2
        } else {
            -(R / (R + p.site.h)).acos()
        };
    }
    p
}

pub fn everest(
    renderer: &Renderer,
    terrain: &mut Surface,
    movie: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = summit();
    if movie {
        let mut out = BufWriter::new(File::create("runs/everest.csv")?);
        writeln!(out, "{HEADER}")?;
        let mut stdout = std::io::stdout().lock();
        let mut motion = BufWriter::new(File::create("runs/terrain-motion.csv")?);
        writeln!(
            motion,
            "frame,level,height_m,agl_m,visible,admitted_bytes,pending,failed"
        )?;
        terrain.settle(mountain(0.));
        for i in 0..=600 {
            let t = i as f64 / 30.;
            let p = mountain(t);
            terrain.update(p);
            let q = terrain.query(target).ok_or("missing target")?;
            writeln!(
                motion,
                "{i},{},{:.3},{:.3},{},{},{},{}",
                q.level,
                q.height,
                p.site.h - terrain.ground,
                terrain.visible.len(),
                terrain.admitted_bytes,
                terrain.pending(),
                terrain.failures()
            )?;
            renderer.draw(p, Mode::default(), terrain);
            stdout.write_all(&renderer.pixels())?;
            write_sample(&mut out, t, p, EARTH)?;
        }
        return Ok(());
    }
    let mut out = BufWriter::new(File::create("runs/summit.csv")?);
    writeln!(
        out,
        "view,limit,requested,actual,face,x,y,stitch,ellipsoid_m,egm2008_m,agl_m,error_m,error_px,screen_x,screen_y,visible_tile,imagery"
    )?;
    for (i, name) in ["valley", "ridge", "side", "12km", "30km", "400km"]
        .iter()
        .enumerate()
    {
        let p = mountain(2. * i as f64);
        for level in [None, Some(4), Some(5), Some(6), Some(7), Some(8)] {
            terrain.review_level = level;
            terrain.target = level.map(|_| target);
            terrain.settle(p);
            let q = terrain.query(target).ok_or("missing target")?;
            let limit = level.map_or("auto".into(), |l| format!("L{l}"));
            if level.is_some_and(|l| q.level != l) {
                return Err("requested level unavailable".into());
            }
            let at = Site {
                h: q.height,
                ..target
            };
            let pixel = p.project(WGS84, at.ecef(WGS84)).unwrap();
            let error = p.focal() * q.error / at.ecef(WGS84).distance(p.site.ecef(WGS84));
            for wire in [false, true] {
                renderer.draw(
                    p,
                    Mode {
                        wire,
                        ..Default::default()
                    },
                    terrain,
                );
                screenshot(
                    renderer,
                    &format!("{name}-{limit}{}", if wire { "-mesh" } else { "" }),
                )?;
            }
            writeln!(
                out,
                "{name},{limit},{},{},{},{},{},{},{:.3},{:.3},{:.3},{:.3},{error:.4},{:.3},{:.3},{},{}",
                terrain.requested_level(p, &q),
                q.level,
                q.key.face,
                q.key.x,
                q.key.y,
                q.stitch,
                q.height,
                q.height - crate::earth::undulation(at),
                p.site.h - terrain.ground,
                q.error,
                pixel.x,
                pixel.y,
                terrain.visible.contains(&(q.key, q.stitch)),
                renderer.image_at(at).unwrap()
            )?;
            if level.is_none() {
                profiles(terrain, name, p)?;
                for (suffix, mode) in [
                    (
                        "no-imagery",
                        Mode {
                            no_imagery: true,
                            ..Default::default()
                        },
                    ),
                    (
                        "no-shadows",
                        Mode {
                            no_shadows: true,
                            ..Default::default()
                        },
                    ),
                ] {
                    renderer.draw(p, mode, terrain);
                    screenshot(renderer, &format!("{name}-{suffix}"))?;
                }
            }
            if i == 4 {
                profiles(terrain, &limit, p)?;
            }
        }
    }
    Ok(())
}

fn profiles(surface: &Surface, label: &str, p: Pose) -> std::io::Result<()> {
    let target = summit();
    let [east, north, _] = target.enu();
    for (name, axis) in [
        ("cross", north),
        ("valley", (north + east * 0.48).normalize()),
    ] {
        let mut out = BufWriter::new(File::create(format!("runs/{name}-{label}.csv"))?);
        writeln!(
            out,
            "offset_m,latitude,longitude,ellipsoid_m,egm2008_m,level,face,x,y,stitch,error_m,screen_x,screen_y,visible_tile,vertex_latitude,vertex_longitude,vertex_ellipsoid_m,source"
        )?;
        for j in -100..=100 {
            let d = f64::from(j * 100);
            let mut site = WGS84.site(target.ecef(WGS84) + axis * d);
            let q = surface
                .query(site)
                .ok_or_else(|| std::io::Error::other("missing triangle"))?;
            site.h = q.height;
            let pixel = p
                .project(WGS84, site.ecef(WGS84))
                .unwrap_or(bevy_math::DVec2::NAN);
            let at = site.ecef(WGS84);
            let vertex = WGS84.site(
                *surface
                    .tile(q.key)
                    .points
                    .iter()
                    .min_by(|a, b| a.distance_squared(at).total_cmp(&b.distance_squared(at)))
                    .unwrap(),
            );
            writeln!(
                out,
                "{d},{:.8},{:.8},{:.3},{:.3},{},{},{},{},{},{:.3},{:.3},{:.3},{},{:.10},{:.10},{:.3},{}",
                site.lat.to_degrees(),
                site.lon.to_degrees(),
                q.height,
                q.height - crate::earth::undulation(site),
                q.level,
                q.key.face,
                q.key.x,
                q.key.y,
                q.stitch,
                q.error,
                pixel.x,
                pixel.y,
                surface.visible.contains(&(q.key, q.stitch)),
                vertex.lat.to_degrees(),
                vertex.lon.to_degrees(),
                vertex.h,
                elevation(surface, site, q.level)
            )?;
        }
    }
    Ok(())
}

#[test]
fn target_and_return() {
    for i in 0..=300 {
        let t = i as f64 / 30.;
        let p = mountain(t);
        assert!(
            p.project(WGS84, summit().ecef(WGS84))
                .unwrap()
                .distance(CENTER)
                < 1e-5
        );
        assert!(
            p.site
                .ecef(WGS84)
                .distance(mountain(20. - t).site.ecef(WGS84))
                < 1e-6
        );
    }
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn forced_cut_matches_the_drawn_triangles() {
    let p = mountain(6.);
    let mut terrain = Surface::new(EARTH, None);
    terrain.target = Some(summit());
    for (level, expected) in [(4, 5503.), (5, 5872.), (6, 8009.), (7, 8021.), (8, 8002.)] {
        terrain.review_level = Some(level);
        terrain.settle(p);
        let sample = terrain.query(summit()).unwrap();
        assert_eq!(sample.level, level);
        assert!(terrain.visible.contains(&(sample.key, sample.stitch)));
        assert!((sample.height - crate::earth::undulation(summit()) - expected).abs() < 1.);
        crate::surface::closed(&terrain);
    }
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn diagnostic_datum_wraps_and_covers_poles() {
    for lat in [-90_f64, 0., 90.] {
        let height = |lon: f64| {
            crate::earth::undulation(Site {
                h: 0.,
                lat: lat.to_radians(),
                lon: lon.to_radians(),
            })
        };
        assert!(height(-180.).is_finite());
        assert_eq!(height(-180.), height(180.));
    }
    assert!((crate::earth::undulation(summit()) + 28.426).abs() < 0.01);
}

#[test]
fn metric_ridge_normals_and_perspective() {
    use crate::tiles::*;
    use bevy_math::DVec3;
    let key = Key::root(0);
    // A triangular prism 320 m across, 640 m along, 80 m high.
    // At the equator +X is up, +Y east, +Z north.
    let origin = DVec3::X * WGS84.a;
    let tile = Tile::build(
        (0..POINTS)
            .map(|a| {
                let x = (a % SIDE) as f64 * 10. - 160.;
                let y = (a / SIDE) as f64 * 20. - 320.;
                origin + DVec3::new(80. - x.abs() * 0.5, x, y)
            })
            .collect(),
        key,
    );
    let mut p = Pose::new(0., 0.);
    p.site = Site {
        lat: 0.,
        lon: 0.,
        h: 0.,
    };
    p.yaw = 0.;
    p.pitch = 0.;
    let pattern = indices(0);
    let (h, n) = tile.ground(WGS84, p.site, &pattern).unwrap();
    assert!((h - 80.).abs() < 1e-8 && n.x > 0.);
    for sign in [-1., 1.] {
        let v = origin + DVec3::new(40., 80. * sign, 100.);
        let q = WGS84.site(v);
        let (height, normal) = tile.ground(WGS84, q, &pattern).unwrap();
        assert!((height - q.h).abs() < 1e-7);
        assert!(normal.distance(DVec3::new(1., 0.5 * sign, 0.).normalize()) < 1e-9);
        for angle in [40., 60., 90.] {
            p.photo.hfov = angle;
            let scale = 800. / (angle.to_radians() / 2.).tan() / 100.;
            let pixel = p.project(WGS84, v).unwrap();
            assert!((pixel.x - 800. - 80. * sign * scale).abs() < 1e-8);
            assert!((pixel.y - 500. + 40. * scale).abs() < 1e-8);
            assert!(p.ray(pixel).distance((v - origin).normalize()) < 1e-10);
        }
    }
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn regional_boundaries_and_alps_share_the_closed_cut() {
    let mut s = Surface::new(EARTH, Some(&detail_path()));
    let mut p = mountain(0.);
    p.pitch = -std::f64::consts::FRAC_PI_2;
    let r = s.region().unwrap();
    for (lat, lon) in [
        (45.8326, 6.8652),
        (27.988, 86.925),
        (27.988, r.bounds[0] + 0.02),
        (27.988, r.bounds[0]),
        (27.988, r.bounds[0] - 0.12),
        (27.988, r.bounds[2]),
        (27.988, 86.925),
    ] {
        p.site = Site {
            lat: f64::to_radians(lat),
            lon: lon.to_radians(),
            h: 10000.,
        };
        s.update(p);
        crate::surface::closed(&s);
        s.settle(p);
        crate::surface::closed(&s);
        let q = s.query(p.site).unwrap();
        assert!(q.normal.dot(p.site.enu()[2]) > 0.);
        assert!((s.pick(p, CENTER).unwrap().h - q.height).abs() < 1e-4);
        if lon == 86.925 {
            assert!(q.level >= 13 && q.height > 8500.)
        }
        if lat > 45. {
            assert_eq!(q.level, 8);
            assert!(q.height > 3200.)
        }
    }
}
