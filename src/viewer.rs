use crate::{bodies::*, flight::*, planet::BodyDefinition, render::*, surface::Surface, verify};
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
    keys: HashSet<KeyCode>,
    mode: Mode,
    pointer: Pointer,
    entry: Option<String>,
    last: Instant,
    title_time: Instant,
    record: Option<BufWriter<File>>,
    recorded: f64,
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
                if let Some(site) = coordinates(entry) {
                    self.app.world_mut().resource_mut::<Flight>().jump(site);
                    self.entry = None;
                }
            }
            _ => {
                if let Some(s) = text
                    && entry.len() < 48
                {
                    entry.extend(s.chars().filter(|c| "0123456789+-,. ".contains(*c)));
                }
            }
        }
    }

    fn press(&mut self, key: KeyCode, el: &ActiveEventLoop) {
        if key == KeyL && self.app.world().resource::<Flight>().target.is_none() {
            self.select(CENTER, false);
            return;
        }
        let mut f = self.app.world_mut().resource_mut::<Flight>();
        match key {
            Escape => el.exit(),
            KeyJ => {
                self.entry = Some(String::new());
                self.keys.clear();
                f.playing = false;
                f.target = None;
            }
            KeyL | KeyU => f.target = None,
            KeyH | Home => f.overview(None),
            Digit9 => f.globe(),
            KeyV => f.level_view(),
            KeyF => {
                f.playing = false;
                f.pose.sun = f.pose.site.enu()[2];
            }
            Tab => {
                let body = self.catalog.next(f.body);
                f.switch(body);
            }
            Space => f.playing = !f.playing,
            KeyT if f.body == EARTH => {
                f.walk_sun = Some(f.pose.sun);
                f.time = 0.;
                f.playing = true;
            }
            KeyR => {
                f.walk_sun = None;
                f.time = 0.;
                f.playing = true;
            }
            Digit1 | Digit2 | Digit3 | Digit4 | Digit5 | Digit6 | Digit7 | Digit8 => {
                f.playing = false;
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
        let f = self.app.world().resource::<Flight>();
        let renderer = self.renderer.as_ref().unwrap();
        let surface = self.app.world().non_send_resource::<Surface>();
        renderer.draw(f.pose, self.mode, surface);
        if std::mem::take(&mut self.capture) {
            let save = || -> Result<(), Box<dyn std::error::Error>> {
                verify::screenshot(renderer, "capture")?;
                let mut file = File::create("runs/capture.csv")?;
                writeln!(file, "{HEADER}")?;
                write_sample(&mut file, 0., f.pose, f.body)?;
                Ok(())
            };
            if let Err(e) = save() {
                eprintln!("capture: {e}");
            }
        }
        if let Some(out) = &mut self.record {
            self.recorded += dt;
            write_sample(out, self.recorded, f.pose, f.body).expect("write recording");
        }
        let window = self.window.as_ref().unwrap();
        if let Some(entry) = &self.entry {
            let hint = if coordinates(entry).is_some() {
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
            window.set_title(&format!("Apsinaut   ·   {kind}   {imagery}   {state}  {:.1}s   EV {:+.2}  {:.0}° {}    h {:.2} m    AGL {:.2} m    {:.5}°  {:.5}°    L{} · {} tiles · {} pending    pitch {:.1}°    ×{}    {:.1} ms",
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
            .with_title("Apsinaut")
            .with_inner_size(LogicalSize::new(1120., 700.));
        let w = Arc::new(el.create_window(attrs).unwrap());
        self.renderer = Some(pollster::block_on(Renderer::new(Some(w.clone()), false)));
        self.last = Instant::now();
        w.request_redraw();
        self.window = Some(w);
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                self.pointer = Pointer::default();
                self.renderer
                    .as_mut()
                    .unwrap()
                    .resize(size.width, size.height);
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
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }
}

pub fn run(
    catalog: Catalog,
    body: BodyDefinition,
    start: Start,
    record: Option<String>,
    once: bool,
    grid: bool,
    detail: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let el = EventLoop::new()?;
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
    if !app.world().resource::<Flight>().playing {
        app.update();
    }
    let mut record = record
        .map(|path| File::create_new(path).map(BufWriter::new))
        .transpose()?;
    if let Some(out) = &mut record {
        writeln!(out, "{HEADER}")?;
        write_sample(out, 0., app.world().resource::<Flight>().pose, body)?;
    }
    let mut viewer = Viewer {
        catalog,
        app,
        window: None,
        renderer: None,
        keys: HashSet::new(),
        pointer: Pointer::default(),
        entry: None,
        mode: Mode {
            grid,
            ..Default::default()
        },
        last: Instant::now(),
        title_time: Instant::now(),
        record,
        recorded: 0.,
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
