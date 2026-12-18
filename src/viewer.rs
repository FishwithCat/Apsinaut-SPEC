use crate::{bodies::*, flight::*, planet::BodyDefinition, render::*, surface::Surface, verify};
use crate::{
    clock::{self, Clock},
    planet::{Frame, Lighting},
};
use crate::{
    geo::{CENTER, Photo, Site, Viewport},
    navigation::coordinates,
};
use bevy_app::App;
use bevy_math::{DVec2, DVec3};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufWriter, Write},
    sync::Arc,
    time::Instant,
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{KeyCode, KeyCode::*, PhysicalKey},
    window::{Window, WindowId},
};

#[derive(Default)]
struct Pointer {
    pixel: Option<DVec2>,
    pressed: Option<DVec2>,
    dragging: bool,
    click: Option<(Instant, DVec2)>,
}

impl Pointer {
    fn motion(&mut self, pixel: Option<DVec2>) -> Option<(DVec2, DVec2)> {
        let previous = self.pixel;
        self.pixel = pixel;
        let Some(to) = pixel else {
            *self = Self::default();
            return None;
        };
        let start = self.pressed?;
        if !self.dragging && to.distance(start) < 4. {
            return None;
        }
        self.click = None;
        let from = if self.dragging { previous? } else { start };
        self.dragging = true;
        Some((from, to))
    }

    fn left(&mut self, down: bool, now: Instant) -> Option<DVec2> {
        if down {
            self.pressed = self.pixel;
            self.dragging = false;
            return None;
        }
        self.pressed.take()?;
        if std::mem::take(&mut self.dragging) {
            return None;
        }
        let pixel = self.pixel?;
        if let Some((time, first)) = self.click.take()
            && now.duration_since(time).as_millis() <= 400
            && first.distance(pixel) <= 6.
        {
            return Some(pixel);
        }
        self.click = Some((now, pixel));
        None
    }
}

pub struct Launch {
    pub start: Start,
    pub clock: Option<Clock>,
}

pub enum Start {
    Route(Option<Track>),
    Globe,
    Jump(Site),
}

struct Viewer {
    catalog: Catalog,
    app: App,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    preparing: Option<std::sync::mpsc::Receiver<Renderer>>,
    keys: HashSet<KeyCode>,
    mode: Mode,
    pointer: Pointer,
    entry: Option<String>,
    entering_date: bool,
    last: Instant,
    title_time: Instant,
    record: Option<BufWriter<File>>,
    recorded: f64,
    first: bool,
    last_work: [f64; 2],
    capture: bool,
    once: bool,
}

impl Viewer {
    fn select(&mut self, pixel: DVec2, descend: bool) {
        let world = self.app.world();
        let surface = world.non_send_resource::<Surface>();
        let f = world.resource::<Flight>();
        if !self.mode.empty
            && f.body == surface.body
            && let Some(site) = surface.pick(f.pose, pixel)
        {
            self.app
                .world_mut()
                .resource_mut::<Flight>()
                .lock(site, descend);
        }
    }

    fn edit(&mut self, code: KeyCode, text: Option<&str>) {
        let entry = self.entry.as_mut().unwrap();
        match code {
            Escape => self.entry = None,
            Backspace => {
                entry.pop();
            }
            Enter | NumpadEnter => {
                if self.entering_date {
                    if let Some(seconds) = clock::parse_utc(entry) {
                        self.app
                            .world_mut()
                            .resource_mut::<Flight>()
                            .set_date(seconds);
                        self.entry = None;
                    }
                } else if let Some(site) = coordinates(entry) {
                    self.app.world_mut().resource_mut::<Flight>().jump(site);
                    self.entry = None;
                }
            }
            _ => {
                if let Some(s) = text
                    && entry.len() < 48
                {
                    let allowed = if self.entering_date {
                        "0123456789-:TtZz"
                    } else {
                        "0123456789+-,. "
                    };
                    entry.extend(s.chars().filter(|c| allowed.contains(*c)));
                }
            }
        }
    }

    fn press(&mut self, key: KeyCode, el: &ActiveEventLoop) {
        if key == KeyK {
            let world = self.app.world();
            let Some(renderer) = &self.renderer else {
                return;
            };
            let pose = world.resource::<Flight>().pose;
            let pixel = self.pointer.pixel.unwrap_or(CENTER);
            crate::diagnostics::inspect(
                world.non_send_resource::<Surface>(),
                renderer,
                pose,
                pixel,
            );
            if matches!(self.mode.probe, Probe::CloudStats | Probe::HistoryStats)
                && !pose.photo.clear
                && renderer.clouds_allocated()
            {
                let pixels = renderer.pixels();
                let at = 4 * (pixel.y as usize * crate::geo::WIDTH as usize + pixel.x as usize);
                let linear = |x: u8| {
                    let v = f64::from(x) / 255.;
                    if v <= 0.04045 {
                        v / 12.92
                    } else {
                        ((v + 0.055) / 1.055).powf(2.4)
                    }
                };
                if matches!(self.mode.probe, Probe::HistoryStats) {
                    let reason = [
                        "accepted",
                        "reset",
                        "empty",
                        "outside",
                        "occluded",
                        "depth",
                        "transmittance",
                    ][(linear(pixels[at]) * 6.).round() as usize];
                    eprintln!("history {reason} weight~{:.3}", linear(pixels[at + 1]));
                    return;
                }
                eprintln!(
                    "cloud samples~{:.0} T~{:.3} distance~{:.3}km reconstruction_weight~{:.3}",
                    linear(pixels[at]) * 608.,
                    linear(pixels[at + 1]),
                    (16. * linear(pixels[at + 2])).exp2() - 1.,
                    f64::from(pixels[at + 3]) / 255.
                );
            }
            return;
        }
        if key == KeyL && self.app.world().resource::<Flight>().target.is_none() {
            self.select(CENTER, false);
            return;
        }
        let mut f = self.app.world_mut().resource_mut::<Flight>();
        match key {
            Escape => el.exit(),
            KeyO | KeyJ => {
                self.entering_date = key == KeyO;
                self.entry = Some(String::new());
                self.keys.clear();
                f.playing = false;
                if key == KeyJ {
                    f.target = None;
                }
            }
            Backslash => f.toggle_frame(),
            Backquote => f.toggle_clock(),
            Semicolon | Quote => {
                if f.track.is_some() {
                    f.take_over();
                }
                let factor = if key == Semicolon { 0.5 } else { 2. };
                f.clock.rate = (f.clock.rate * factor).clamp(1., clock::MAX_RATE);
            }
            PageUp | PageDown => {
                let t = f.time + if key == PageUp { 5. } else { -5. };
                f.seek(t);
            }
            KeyL | KeyU => f.target = None,
            KeyH | Home => f.overview(None),
            Digit9 => f.globe(),
            KeyV => f.level_view(),
            KeyF => {
                f.take_over();
                f.clock.lighting = Lighting::Manual;
                f.pose.sun = f.pose.site.enu()[2];
            }
            Tab => {
                let body = self.catalog.next(f.body);
                f.switch(body);
            }
            Space => f.toggle_playback(),
            KeyT if f.body == EARTH => {
                f.walk_sun = Some(f.pose.sun);
                f.seek(0.);
            }
            KeyR => {
                f.walk_sun = None;
                f.seek(0.);
            }
            Digit1 | Digit2 | Digit3 | Digit4 | Digit5 | Digit6 | Digit7 | Digit8 => {
                f.take_over();
                f.clock.frame = Frame::Body;
                f.target = None;
                f.land = matches!(key, Digit1 | Digit7);
                f.ground = 0.;
                f.pose = preset(
                    f.body,
                    match key {
                        Digit1 => 1,
                        Digit2 => 2,
                        Digit3 => 3,
                        Digit4 => 4,
                        Digit5 => 5,
                        Digit6 => 6,
                        Digit7 => 7,
                        _ => 8,
                    },
                );
            }
            KeyY if crate::earth::options().clouds
                && crate::earth::options().cloud_mode == CloudMode::History =>
            {
                self.mode.probe = if matches!(self.mode.probe, Probe::HistoryStats) {
                    Probe::Off
                } else {
                    Probe::HistoryStats
                }
            }
            KeyN => {
                self.mode.probe = if matches!(self.mode.probe, Probe::CloudStats) {
                    Probe::Off
                } else {
                    Probe::CloudStats
                }
            }
            KeyM => self.mode.wire = !self.mode.wire,
            KeyI => self.mode.base_image = !self.mode.base_image,
            KeyG => self.mode.grid = !self.mode.grid,
            KeyB => self.mode.empty = !self.mode.empty,
            Equal => f.speed = (f.speed * 2.).min(32.),
            Minus => f.speed = (f.speed * 0.5).max(1. / 32.),
            KeyP => self.capture = true,
            Comma | Period | KeyC | KeyZ | KeyX | Digit0 => {
                if f.track.is_some() && f.walk_sun.is_none() {
                    f.playing = false;
                }
                let photo = &mut f.pose.photo;
                match key {
                    Comma => photo.ev = (photo.ev - 0.25).max(-4.),
                    Period => photo.ev = (photo.ev + 0.25).min(4.),
                    KeyC => photo.clear = !photo.clear,
                    KeyZ => photo.hfov = (photo.hfov - 5.).max(35.),
                    KeyX => photo.hfov = (photo.hfov + 5.).min(90.),
                    _ => *photo = Photo::default(),
                }
            }
            _ => {}
        }
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        if dt > 0.05 {
            crate::startup::hitch(dt, self.last_work);
        }
        let axis = |pos, neg| {
            self.keys.contains(&pos) as u8 as f64 - self.keys.contains(&neg) as u8 as f64
        };
        *self.app.world_mut().resource_mut::<Input>() = Input {
            dt,
            movement: DVec3::new(axis(KeyD, KeyA), axis(KeyW, KeyS), axis(KeyE, KeyQ)),
            turn: axis(ArrowRight, ArrowLeft),
            tilt: axis(ArrowUp, ArrowDown),
            solar: axis(BracketRight, BracketLeft) * 0.35,
        };
        self.app.update();
        let updated = Instant::now();
        let f = self.app.world().resource::<Flight>();
        let renderer = self.renderer.as_ref().unwrap();
        let surface = self.app.world().non_send_resource::<Surface>();
        self.mode.time = Some(f.clock.seconds);
        self.mode.cut = f.cut;
        renderer.draw(f.pose, self.mode, surface);
        self.last_work = [
            (updated - now).as_secs_f64(),
            updated.elapsed().as_secs_f64(),
        ];
        if std::mem::take(&mut self.first) {
            crate::startup::mark("first_redraw_return");
        }
        if std::mem::take(&mut self.capture) {
            let save = || -> Result<(), Box<dyn std::error::Error>> {
                verify::screenshot(renderer, "capture")?;
                let mut file = File::create("runs/capture.csv")?;
                writeln!(file, "{HEADER}")?;
                f.write(&mut file, 0.)?;
                Ok(())
            };
            if let Err(e) = save() {
                eprintln!("capture: {e}");
            }
        }
        if let Some(out) = &mut self.record {
            self.recorded += dt;
            f.write(out, self.recorded).expect("write recording");
        }
        let window = self.window.as_ref().unwrap();
        if let Some(entry) = &self.entry {
            let hint = if self.entering_date {
                if clock::parse_utc(entry).is_some() {
                    "Enter to set UTC"
                } else {
                    "YYYY-MM-DDTHH:MM:SSZ (1800–2199)"
                }
            } else if coordinates(entry).is_some() {
                "Enter to fly"
            } else {
                "latitude [-90,90], longitude [-180,180]"
            };
            window.set_title(&format!(
                "Apsinaut   ·   {entry}_    {hint}    Esc to cancel"
            ));
        } else if now.duration_since(self.title_time).as_millis() >= 200 {
            let p = f.pose.site;
            let state = if let Some(t) = &f.target {
                format!(
                    "{} {:.5}° {:.5}°",
                    if t.descending {
                        "LAND"
                    } else if p.h - f.ground < 1.71 {
                        "LOCK · V level view"
                    } else {
                        "LOCK"
                    },
                    t.site.lat.to_degrees(),
                    t.site.lon.to_degrees()
                )
            } else if f.playing {
                "PLAY".into()
            } else {
                "HOLD".into()
            };
            let kind = if self.mode.empty {
                "Clear"
            } else if f.body.analytic() {
                "Sphere"
            } else {
                f.body.name()
            };
            let imagery = renderer.imagery().map_or(String::new(), |s| {
                format!("{} {}/{}", s.label, s.ready, s.wanted)
            });
            let clock = if f.clock == Clock::default() {
                String::new()
            } else {
                format!(
                    "{}  {:?}  {}  {}× {}",
                    clock::utc(f.clock.seconds),
                    f.clock.frame,
                    match f.clock.lighting {
                        Lighting::Manual => "Manual",
                        Lighting::Relative { .. } => "Relative",
                        Lighting::Date => "Date",
                    },
                    f.clock.rate,
                    if f.clock.paused || f.replay_held() {
                        "PAUSED"
                    } else {
                        ""
                    }
                )
            };
            window.set_title(&format!("Apsinaut   ·   {kind}   {clock}   {imagery}   {state}  {:.1}s   EV {:+.2}  {:.0}° {}    h {:.2} m    AGL {:.2} m    {:.5}°  {:.5}°    L{} · {} tiles · {} pending    pitch {:.1}°    ×{}    {:.1} ms",
                f.time,f.pose.photo.ev,f.pose.photo.hfov,if f.pose.photo.clear {"clear"}else {""},p.h,p.h-f.ground,p.lat.to_degrees(),p.lon.to_degrees(),surface.level,surface.visible.len(),surface.pending(),f.pose.pitch.to_degrees(),f.speed,dt*1000.));
            self.title_time = now;
        }
        if self.once && !f.playing && !f.target.as_ref().is_some_and(|t| t.descending) {
            el.exit();
        } else {
            window.request_redraw()
        }
    }
}

impl ApplicationHandler for Viewer {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Apsinaut · Loading…")
            .with_inner_size(LogicalSize::new(1120., 700.));
        let w = Arc::new(el.create_window(attrs).unwrap());
        crate::startup::mark("window_created");
        let renderer = pollster::block_on(Renderer::new(Some(w.clone()), false));
        crate::startup::mark("device_mesh_present_ready");
        // Keep the window event loop responsive during local decoding and
        // pipeline compilation. Only the main thread touches the drawable.
        let body = self.app.world().resource::<Flight>().body;
        let wake = w.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.preparing = Some(rx);
        std::thread::spawn(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| renderer.prepare(body)));
            if result.is_ok() {
                let _ = tx.send(renderer);
            }
            drop(tx);
            wake.request_redraw();
        });
        self.window = Some(w);
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                self.pointer = Pointer::default();
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.pointer = Pointer::default();
            }
            WindowEvent::CursorLeft { .. } => self.pointer = Pointer::default(),
            WindowEvent::CursorMoved { position, .. } => {
                let size = self.window.as_ref().unwrap().inner_size();
                let pixel = Viewport::new(size.width, size.height)
                    .pixel(DVec2::new(position.x, position.y));
                if let Some((from, to)) = self.pointer.motion(pixel)
                    && self.entry.is_none()
                {
                    self.app.world_mut().resource_mut::<Flight>().drag(from, to);
                }
            }
            WindowEvent::MouseInput { state, button, .. } if self.entry.is_none() => match button {
                MouseButton::Left => {
                    if let Some(pixel) = self.pointer.left(state.is_pressed(), Instant::now()) {
                        self.select(pixel, true);
                    }
                }
                MouseButton::Right if state.is_pressed() => {
                    if let Some(pixel) = self.pointer.pixel {
                        self.select(pixel, false);
                    }
                }
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. }
                if self.entry.is_none() && self.pointer.pixel.is_some() =>
            {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(pos) => {
                        pos.y / (40. * self.window.as_ref().unwrap().scale_factor())
                    }
                };
                if steps != 0. {
                    self.app.world_mut().resource_mut::<Flight>().zoom(steps);
                }
            }
            WindowEvent::PinchGesture { delta, .. }
                if self.entry.is_none() && self.pointer.pixel.is_some() && delta != 0. =>
            {
                self.app
                    .world_mut()
                    .resource_mut::<Flight>()
                    .zoom(delta * 6.);
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        text,
                        repeat,
                        ..
                    },
                ..
            } => {
                if !state.is_pressed() {
                    self.keys.remove(&code);
                } else if self.entry.is_some() {
                    self.edit(code, text.as_deref());
                } else if !repeat {
                    self.keys.insert(code);
                    self.press(code, el);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(rx) = &self.preparing {
                    use std::sync::mpsc::TryRecvError;
                    let mut renderer = match rx.try_recv() {
                        Ok(renderer) => renderer,
                        Err(TryRecvError::Empty) => return,
                        Err(TryRecvError::Disconnected) => panic!("renderer preparation failed"),
                    };
                    let size = self.window.as_ref().unwrap().inner_size();
                    renderer.resize(size.width, size.height);
                    self.renderer = Some(renderer);
                    self.preparing = None;
                    self.last = Instant::now();
                    self.title_time = self.last;
                    crate::startup::mark("input_ready");
                }
                self.redraw(el)
            }
            _ => {}
        }
    }
}

pub fn run(
    catalog: Catalog,
    body: BodyDefinition,
    Launch { start, clock }: Launch,
    record: Option<String>,
    once: bool,
    grid: bool,
    detail: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    crate::startup::mark("event_loop");
    let el = EventLoop::new()?;
    crate::startup::mark("terrain_begin");
    let mut app = match start {
        Start::Route(track) => simulation(body, track, detail),
        _ => {
            let mut app = simulation(body, None, detail);
            let mut f = app.world_mut().resource_mut::<Flight>();
            if let Start::Jump(site) = start {
                f.jump(site);
            } else {
                f.globe();
            }
            app
        }
    };
    if let Some(c) = clock {
        // Establish the requested view at this epoch before attaching
        // the space camera. The first view must match in both frames.
        app.world_mut().resource_mut::<Flight>().clock = Clock {
            frame: Frame::Body,
            ..c
        };
        app.update();
        app.world_mut().resource_mut::<Flight>().clock.frame = c.frame;
    } else if !app.world().resource::<Flight>().playing {
        app.update();
    }
    let mut record = record
        .map(|path| File::create_new(path).map(BufWriter::new))
        .transpose()?;
    if let Some(out) = &mut record {
        writeln!(out, "{HEADER}")?;
        app.world().resource::<Flight>().write(out, 0.)?;
    }
    crate::startup::mark("terrain_ready");
    let mut viewer = Viewer {
        catalog,
        app,
        window: None,
        renderer: None,
        preparing: None,
        keys: HashSet::new(),
        pointer: Pointer::default(),
        entry: None,
        entering_date: false,
        mode: Mode {
            grid,
            ..Default::default()
        },
        last: Instant::now(),
        title_time: Instant::now(),
        record,
        recorded: 0.,
        first: true,
        last_work: [0.; 2],
        capture: false,
        once,
    };
    el.run_app(&mut viewer)?;
    if let Some(out) = &mut viewer.record {
        out.flush()?
    }
    Ok(())
}

#[test]
fn double_click_excludes_drags_black_bars_and_slow_pairs() {
    let mut pointer = Pointer::default();
    let now = Instant::now();
    let click = |p: &mut Pointer, ms| {
        let time = now + std::time::Duration::from_millis(ms);
        p.left(true, time);
        p.left(false, time)
    };
    pointer.motion(None);
    assert_eq!(click(&mut pointer, 0), None);
    pointer.motion(Some(CENTER));
    assert_eq!(click(&mut pointer, 50), None);
    assert_eq!(click(&mut pointer, 600), None);
    pointer.left(true, now);
    assert!(pointer.motion(Some(CENTER + DVec2::X)).is_none());
    assert!(pointer.motion(Some(CENTER + DVec2::X * 12.)).is_some());
    pointer.motion(Some(CENTER));
    assert_eq!(pointer.left(false, now), None);
    assert_eq!(click(&mut pointer, 700), None);
    assert_eq!(click(&mut pointer, 900), Some(CENTER));
}
