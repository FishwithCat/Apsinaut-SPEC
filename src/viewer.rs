use crate::{flight::*, geo::*, render::*, surface::Surface, verify};
use bevy_app::App;
use bevy_math::DVec3;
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
    event::{KeyEvent, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{KeyCode, KeyCode::*, PhysicalKey},
    window::{Window, WindowId},
};

struct Viewer {
    app: App,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    keys: HashSet<KeyCode>,
    mode: Mode,
    last: Instant,
    title_time: Instant,
    record: Option<BufWriter<File>>,
    recorded: f64,
    capture: bool,
    once: bool,
}

impl Viewer {
    fn press(&mut self, key: KeyCode, el: &ActiveEventLoop) {
        let mut f = self.app.world_mut().resource_mut::<Flight>();
        match key {
            Escape => el.exit(),
            Space => f.playing = !f.playing,
            KeyT if f.earth == WGS84 => {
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
                f.land = matches!(key, Digit1 | Digit7);
                f.ground = 0.;
                f.pose = preset(
                    f.earth,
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
        renderer.draw(f.earth, f.pose, self.mode, surface);
        if std::mem::take(&mut self.capture) {
            let save = || -> Result<(), Box<dyn std::error::Error>> {
                verify::screenshot(renderer, "capture")?;
                let mut file = File::create("runs/capture.csv")?;
                writeln!(file, "{HEADER}")?;
                write_sample(&mut file, 0., f.pose)?;
                Ok(())
            };
            if let Err(e) = save() {
                eprintln!("capture: {e}");
            }
        }
        if let Some(out) = &mut self.record {
            self.recorded += dt;
            write_sample(out, self.recorded, f.pose).expect("write recording");
        }
        let window = self.window.as_ref().unwrap();
        if now.duration_since(self.title_time).as_millis() >= 200 {
            let p = f.pose.site;
            let state = if f.playing { "PLAY" } else { "HOLD" };
            let kind = if self.mode.empty {
                "Clear"
            } else if f.earth == SPHERE {
                "Sphere"
            } else {
                "WGS84"
            };
            window.set_title(&format!("Apsinaut   ·   {kind}    {state}  {:.1}s   EV {:+.2}  {:.0}° {}    h {:.2} m    AGL {:.2} m    {:.5}°  {:.5}°    L{} · {} tiles · {} pending    pitch {:.1}°    ×{}    {:.1} ms",
                f.time,f.pose.photo.ev,f.pose.photo.hfov,if f.pose.photo.clear {"clear"}else {""},p.h,p.h-f.ground,p.lat.to_degrees(),p.lon.to_degrees(),surface.level,surface.visible.len(),surface.pending(),f.pose.pitch.to_degrees(),f.speed,dt*1000.));
            self.title_time = now;
        }
        if self.once && !f.playing {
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
            WindowEvent::Resized(size) => self
                .renderer
                .as_mut()
                .unwrap()
                .resize(size.width, size.height),
            WindowEvent::Focused(false) => self.keys.clear(),
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        repeat: false,
                        ..
                    },
                ..
            } => {
                if state.is_pressed() {
                    self.keys.insert(code);
                    self.press(code, el);
                } else {
                    self.keys.remove(&code);
                }
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }
}

pub fn run(
    earth: Earth,
    track: Option<Track>,
    record: Option<String>,
    once: bool,
    grid: bool,
    detail: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let el = EventLoop::new()?;
    let app = simulation(earth, track, detail);
    let mut record = record
        .map(|path| File::create_new(path).map(BufWriter::new))
        .transpose()?;
    if let Some(out) = &mut record {
        writeln!(out, "{HEADER}")?;
        write_sample(out, 0., app.world().resource::<Flight>().pose)?;
    }
    let mut viewer = Viewer {
        app,
        window: None,
        renderer: None,
        keys: HashSet::new(),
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
