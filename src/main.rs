mod aps3;
mod aps4;
mod atmosphere;
mod bench;
mod bodies;
mod cache;
mod capture;
mod clock;
mod diagnostics;
mod earth;
mod flight;
mod geo;
mod imagery;
mod landcover;
mod navigation;
mod planet;
mod relief;
mod render;
mod review;
mod rocks;
mod routes;
mod startup;
mod stream;
mod surface;
mod terrain;
mod tiles;
mod verify;
mod verify_disc;
mod viewer;
mod water;
mod weather;

const USAGE: &str =
    "apsinaut [--body earth|dry-test|ID] [--bodies FILE] [--offline] [--sphere] [--no-detail] [--no-imagery] [--no-orbit] [--no-lights] [--legacy-weather] [--fixed-weather] [--no-clouds] [--no-water] [--grid] [--globe | --goto LAT,LON] [--record FILE] [--replay FILE] [--once]
[--date YYYY-MM-DDTHH:MM:SSZ] [--time-scale 1..86400] [--paused] [--space]
[--assets DIR] [--aps3] [--remote URL] [--cache DIR] [--cache-mib 0..10240] [--stream-stats]
apsinaut --bench empty|earth|soak
apsinaut --review everest|everest-movie|ground|ground-movie|pack|atlas|orbit|weather|views|bench|movie|errors|errors16|ablate|reference
[--terrain-lod adaptive|hysteresis|morph] [--segments all|dawn|up,down,mountain,coast,...] [--timeline]
[--air-mode default|single|march|refresh]
[--cloud-mode baseline|planes|clip|filter|linear|dense|adaptive|balanced|stable|history|density|shadow|scatter]
apsinaut --verify | --verify-switches | --verify-stream
apsinaut --tour sunset|scan|day|spin|weather|sea [--once]
apsinaut --frames flight|compare|sunset|scan|day|spin|weather|sea (raw RGBA 1600x1000 30 fps to stdout)

9 sunlit globe, H fit globe, drag rotate, scroll/pinch zoom, double-click to land
right-click lock, L toggle center lock, U unlock, V level view, J enter latitude,longitude, F light this side
O enter UTC, backquote pause/resume clock, ; and quote halve/double clock rate, backslash toggle space, PageUp/Down seek ±5s
Tab next body, WASD move, E/Q ascend/descend, arrows look, +/- speed, [ ] sun
comma/period exposure, Z/X field of view, C clear sky, I toggle imagery, M terrain mesh, K inspect cursor, N cloud diagnostics, Y history diagnostics (--cloud-mode history), 0 reset photo settings
1-8 presets (7 low sun, 8 coast), T rim walk, Space pause/resume, R restart, G grid, B clear, P capture, Esc quit";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entered = std::time::Instant::now();
    let mut segments = None;
    let mut args = std::env::args().skip(1);
    let mut catalog = bodies::Catalog::default();
    let mut selected = None;
    let mut sphere = false;
    let mut start = None;
    let mut clock = None;
    let mut tour = None;
    let mut replay = None;
    let mut record = None;

    let mut options = earth::Options::default();
    let mut offline = false;
    let mut once = false;
    let mut grid = false;
    let mut detail = true;
    let mut imagery = true;
    let mut bench_mode = None;
    let mut switches = false;
    let mut streaming = false;
    let mut verify_mode = false;
    let mut frames = None;
    let mut review = None;
    // Finder may launch the .app with / as its working directory.
    if std::env::current_dir()? == std::path::Path::new("/") {
        let home = std::env::var_os("HOME").ok_or("missing HOME")?;
        let dir = std::path::PathBuf::from(home).join("Library/Application Support/Apsinaut");
        std::fs::create_dir_all(&dir)?;
        std::env::set_current_dir(dir)?;
    }
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--date" | "--time-scale" | "--paused" | "--space" => {
                let c = clock.get_or_insert_with(|| clock::Clock {
                    paused: false,
                    lighting: planet::Lighting::Date,
                    ..Default::default()
                });
                match arg.as_str() {
                    "--date" => {
                        c.seconds = clock::parse_utc(&args.next().ok_or(USAGE)?)
                            .ok_or("expected UTC YYYY-MM-DDTHH:MM:SSZ in years 1800..2199")?
                    }
                    "--time-scale" => c.rate = args.next().ok_or(USAGE)?.parse()?,
                    "--paused" => c.paused = true,
                    _ => c.frame = planet::Frame::Space,
                }
                if !c.valid() {
                    return Err(USAGE.into());
                }
            }
            "--timeline" => startup::start(entered),
            "--terrain-lod" => {
                options.lod = match args.next().as_deref() {
                    Some("adaptive") => surface::Lod::Adaptive,
                    Some("hysteresis") => surface::Lod::Hysteresis,
                    Some("morph") => surface::Lod::Morph,
                    _ => return Err(USAGE.into()),
                };
            }
            "--air-mode" => {
                options.air_mode = match args.next().as_deref() {
                    Some("default") => atmosphere::Mode::Default,
                    Some("single") => atmosphere::Mode::Single,
                    Some("march") => atmosphere::Mode::March,
                    Some("refresh") => atmosphere::Mode::Refresh,
                    _ => return Err(USAGE.into()),
                };
            }
            "--cloud-mode" => {
                options.cloud_mode = render::CloudMode::parse(&args.next().ok_or(USAGE)?)?
            }
            "--segments" => segments = Some(args.next().ok_or(USAGE)?),
            "--bench" => {
                bench_mode = Some(match args.next().as_deref() {
                    Some("empty") => "empty",
                    Some("earth") => "earth",
                    Some("soak") => "soak",
                    _ => return Err(USAGE.into()),
                });
            }
            "--globe" if start.is_none() => start = Some(viewer::Start::Globe),
            "--goto" if start.is_none() => {
                let site = navigation::coordinates(&args.next().ok_or(USAGE)?)
                    .ok_or("expected latitude,longitude in degrees")?;
                start = Some(viewer::Start::Jump(site));
            }
            "--body" => selected = Some(args.next().ok_or(USAGE)?),
            "--bodies" => catalog.extend(&std::fs::read_to_string(args.next().ok_or(USAGE)?)?)?,
            "--offline" => offline = true,
            "--remote" => {
                let url = args.next().ok_or(USAGE)?;
                if !matches!(reqwest::Url::parse(&url)?.scheme(), "http" | "https") {
                    return Err(USAGE.into());
                }
                options.remote = Some(url)
            }
            "--cache" => options.cache = args.next().ok_or(USAGE)?.into(),
            "--cache-mib" => {
                let mib = args.next().ok_or(USAGE)?.parse::<u64>()?;
                if mib > 10240 {
                    return Err(USAGE.into());
                }
                options.limit = mib << 20;
            }
            "--assets" => options.assets = args.next().ok_or(USAGE)?.into(),
            "--aps3" => options.legacy = true,
            "--stream-stats" => options.stats = true,
            "--tour" => tour = Some(args.next().ok_or(USAGE)?),
            "--review" => review = Some(args.next().ok_or(USAGE)?),
            "--frames" => frames = Some(args.next().ok_or(USAGE)?),
            "--verify-switches" => switches = true,
            "--verify" => verify_mode = true,
            "--verify-stream" => streaming = true,
            "--no-orbit" => options.orbit = false,
            "--no-lights" => options.lights = false,
            "--no-clouds" => options.clouds = false,
            "--no-water" => options.water = false,
            "--fixed-weather" => options.fixed_weather = true,
            "--legacy-weather" => options.legacy_weather = true,
            "--no-detail" => detail = false,
            "--no-imagery" => imagery = false,
            "--sphere" => sphere = true,
            "--record" => record = Some(args.next().ok_or(USAGE)?),
            "--replay" => replay = Some(args.next().ok_or(USAGE)?),
            "--once" => once = true,
            "--grid" => grid = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => return Err(USAGE.into()),
        }
    }
    if sphere && selected.is_some() || tour.is_some() && replay.is_some() {
        return Err(USAGE.into());
    }
    let mut body = if sphere {
        bodies::CHECK
    } else {
        catalog.get(selected.as_deref().unwrap_or(catalog.default_body().name()))?
    };
    let track = if let Some(path) = replay {
        let track = flight::Track::load(&path, &catalog)?;
        if (selected.is_some() || sphere) && body != track.body(0.) {
            return Err("replay starts on a different body".into());
        }
        body = track.body(0.);
        Some(track)
    } else {
        tour.map(|name| flight::Track::tour(&name, body))
            .transpose()?
    };
    let outputs = [
        review.is_some(),
        frames.is_some(),
        switches,
        verify_mode,
        streaming,
        bench_mode.is_some(),
    ]
    .into_iter()
    .filter(|v| *v)
    .count();
    if let Some(c) = clock {
        if track.is_some() || outputs != 0 {
            return Err("time options require live navigation".into());
        }
        if c.frame == planet::Frame::Space {
            if matches!(start, Some(viewer::Start::Jump(_))) {
                return Err("landing locks to the body, incompatible with --space".into());
            }
            start = Some(viewer::Start::Globe);
        }
    }
    if segments.is_some() && review.is_none()
        || start.is_some() && (track.is_some() || outputs != 0)
        || outputs > 1
        || (outputs > 0 && (track.is_some() || record.is_some() || grid || once))
        || (sphere && frames.is_some())
        || (switches && (sphere || selected.is_some() || !cfg!(feature = "earth-data")))
    {
        return Err(USAGE.into());
    }
    std::fs::create_dir_all("runs")?;
    if offline {
        options.remote = None
    }
    options.interactive = outputs == 0;
    // For a local ground route, spend a bounded startup budget on the
    // first contact mesh. A globe, jump or remote view starts on roots.
    options.warm_start = options.interactive && start.is_none() && options.remote.is_none();
    stream::STATS.store(options.stats, std::sync::atomic::Ordering::Relaxed);
    // An absent installed pack falls back to global terrain. A flat
    // mirror or cache-only layout is still supported for streaming.
    let pack = options.region_dir();
    options.regional = detail;
    options.orbit &= detail;
    if options.assets.join("packs").is_dir()
        && !pack.join("detail.aps4").is_file()
        && options.remote.is_none()
    {
        options.regional = false;
    }
    options.imagery = imagery;
    let detail = detail.then(|| options.region_dir().join("detail.tiles"));
    earth::OPTIONS.set(options).ok().expect("launch options");
    if let Some(name) = review {
        if body != bodies::EARTH {
            return Err(USAGE.into());
        }
        return review::run(&name, detail.as_deref(), segments.as_deref());
    }
    if let Some(name) = frames {
        return capture::run(body, &name, detail.as_deref());
    }
    if switches {
        return verify::switches(detail.as_deref());
    }
    if streaming {
        if body != bodies::EARTH {
            return Err(USAGE.into());
        }
        return Ok(verify::streaming(detail.as_deref())?);
    }
    if verify_mode {
        return verify::run(body, detail.as_deref());
    }
    if let Some(name) = bench_mode {
        return Ok(bench::run(body, name, detail.as_deref())?);
    }
    viewer::run(
        catalog,
        body,
        viewer::Launch {
            start: start.unwrap_or(viewer::Start::Route(track)),
            clock,
        },
        record,
        once,
        grid,
        detail.as_deref(),
    )
}
