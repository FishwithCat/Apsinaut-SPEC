mod atmosphere;
mod bench;
mod capture;
mod flight;
mod geo;
mod render;
mod rocks;
mod surface;
mod terrain;
mod tiles;
mod verify;
mod viewer;

const USAGE: &str =
    "apsinaut [--sphere] [--no-detail] [--grid] [--record FILE] [--replay FILE] [--once]
apsinaut --bench empty|earth|soak
apsinaut --verify
apsinaut --tour sunset|scan [--once]
apsinaut --frames flight|sunset|scan (raw RGBA 1600x1000 30 fps to stdout)

WASD move, E/Q ascend/descend, arrows look, +/- speed, [ ] sun
comma/period exposure, Z/X field of view, C clear sky, 0 reset photo settings
1-8 presets (7 low sun, 8 coast), T rim walk, Space pause/resume, R restart, G grid, B clear, P capture, Esc quit";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut earth = geo::WGS84;
    let mut record = None;
    let mut track = None;
    let mut once = false;
    let mut grid = false;
    let mut detail = true;
    let mut bench_mode = None;
    let mut verify_mode = false;
    let mut frames = None;
    // Finder may launch the .app with / as its working directory.
    if std::env::current_dir()? == std::path::Path::new("/") {
        let home = std::env::var_os("HOME").ok_or("missing HOME")?;
        let dir = std::path::PathBuf::from(home).join("Library/Application Support/Apsinaut");
        std::fs::create_dir_all(&dir)?;
        std::env::set_current_dir(dir)?;
    }
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bench" => {
                bench_mode = Some(match args.next().as_deref() {
                    Some("empty") => "empty",
                    Some("earth") => "earth",
                    Some("soak") => "soak",
                    _ => return Err(USAGE.into()),
                });
            }
            "--tour" => track = Some(flight::Track::tour(&args.next().ok_or(USAGE)?)?),
            "--frames" => frames = Some(args.next().ok_or(USAGE)?),
            "--verify" => verify_mode = true,
            "--no-detail" => detail = false,
            "--sphere" => earth = geo::SPHERE,
            "--record" => record = Some(args.next().ok_or(USAGE)?),
            "--replay" => track = Some(flight::Track::load(&args.next().ok_or(USAGE)?)?),
            "--once" => once = true,
            "--grid" => grid = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => return Err(USAGE.into()),
        }
    }
    if frames.is_some()
        && (verify_mode
            || bench_mode.is_some()
            || track.is_some()
            || record.is_some()
            || earth != geo::WGS84
            || grid
            || once)
    {
        return Err(USAGE.into());
    }
    std::fs::create_dir_all("runs")?;
    let detail = (detail && earth == geo::WGS84).then(surface::detail_path);
    if let Some(name) = frames {
        return capture::run(&name, detail.as_deref());
    }
    if verify_mode {
        return verify::run(detail.as_deref());
    }
    if let Some(name) = bench_mode {
        return Ok(bench::run(name, detail.as_deref())?);
    }
    viewer::run(earth, track, record, once, grid, detail.as_deref())
}
