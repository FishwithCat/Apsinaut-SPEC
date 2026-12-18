//! Independent experiments. The reference always keeps the frozen integration
//! grid, four or sixteen midpoints per cell, full resolution and no temporal feedback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudMode {
    Baseline,
    Planes,
    Clip,
    Filter,
    Linear,
    Dense,
    Adaptive,
    Balanced,
    #[default]
    Stable,
    History,
    Density,
    Shadow,
    Scatter,
}
impl CloudMode {
    pub fn parse(name: &str) -> Result<Self, &'static str> {
        Ok(match name {
            "baseline" => Self::Baseline,
            "planes" => Self::Planes,
            "clip" => Self::Clip,
            "filter" => Self::Filter,
            "linear" => Self::Linear,
            "stable" => Self::Stable,
            "balanced" => Self::Balanced,
            "adaptive" => Self::Adaptive,
            "dense" => Self::Dense,
            "history" => Self::History,
            "density" => Self::Density,
            "shadow" => Self::Shadow,
            "scatter" => Self::Scatter,
            _ => return Err("unknown cloud mode"),
        })
    }
    pub fn balanced(self) -> bool {
        matches!(
            self,
            Self::Stable | Self::Balanced | Self::Density | Self::Shadow | Self::Scatter
        )
    }
    // Preserve the field and lighting of each experiment in its reference.
    // Sampling and reconstruction experiments always use the frozen reference.
    pub fn for_pass(self, reference: bool) -> Self {
        if reference && !self.balanced() {
            Self::Baseline
        } else {
            self
        }
    }
    pub fn shader(self, reference_samples: Option<u32>) -> String {
        let reference = reference_samples.is_some();
        let count = reference_samples.unwrap_or(if matches!(self, Self::Dense | Self::History) {
            4
        } else {
            2
        });
        format!(
            "const SAMPLES:i32={count}; const BALANCED:bool={}; const ADAPT:bool={};
            const PLANES:bool={}; const CLIP:bool={}; const FILTER_DETAIL:bool={}; const LINEAR_ONLY:bool={};
            const STABLE:bool={}; const DENSITY_DETAIL:bool={}; const SELF_SHADOW:bool={}; const MULTI_SCATTER:bool={};\n",
            self.balanced() && !reference,
            matches!(self, Self::Adaptive | Self::History),
            self == Self::Planes,
            self == Self::Clip,
            self == Self::Filter,
            self == Self::Linear,
            self == Self::Stable && !reference,
            self == Self::Density,
            self == Self::Shadow,
            self == Self::Scatter
        )
    }
}

#[test]
fn independent_cloud_references() {
    assert_eq!(CloudMode::default(), CloudMode::Stable);
    let stable = CloudMode::parse("stable").unwrap();
    let previous = CloudMode::parse("balanced").unwrap();
    assert!(stable.shader(None).contains("STABLE:bool=true"));
    assert!(previous.shader(None).contains("STABLE:bool=false"));
    for count in [4, 16] {
        let shader = stable.for_pass(true).shader(Some(count));
        assert_eq!(shader, previous.for_pass(true).shader(Some(count)));
        assert!(shader.contains(&format!("SAMPLES:i32={count}")));
        assert!(!shader.contains("bool=true"));
    }
    assert_eq!(CloudMode::History.for_pass(true), CloudMode::Baseline);
    for name in ["density", "shadow", "scatter"] {
        let mode = CloudMode::parse(name).unwrap();
        let reference = mode.for_pass(true);
        assert_eq!(mode, reference);
        assert!(mode.shader(None).contains("BALANCED:bool=true"));
        let shader = reference.shader(Some(4));
        assert!(shader.contains("SAMPLES:i32=4"));
        assert_eq!(shader.matches("bool=true").count(), 1);
    }
}

use super::*;
use bevy_math::DVec4;

pub(super) struct History {
    resolve: Pass,
    pub output: TextureView,
    raw: TextureView,
    color: Texture,
    depth: Texture,
    transform: Buffer,
    previous: Option<(Pose, u64, Option<f64>, u64)>,
    drift: DVec4,
}

fn compatible(last: Pose, now: Pose, dt: f64) -> bool {
    (0. ..=0.1).contains(&dt)
        && (dt > 0. || last != now)
        && last.photo == now.photo
        && last.sun.dot(now.sun) > 0.99999
        && last.camera()[2].dot(now.camera()[2]) > 0.998
        && last.camera()[0].dot(now.camera()[0]) > 0.998
}

impl History {
    pub fn new(renderer: &Renderer, raw: &TextureView, sampler: &Sampler, layers: &str) -> Self {
        let device = &renderer.device;
        let create = |format, size, usage| {
            device.create_texture(&TextureDescriptor {
                label: Some("cloud reprojection"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                view_formats: &[],
                usage: TextureUsages::TEXTURE_BINDING | usage,
            })
        };
        let half = raw.texture().size();
        let output = create(
            TextureFormat::Rgba16Float,
            half,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        )
        .create_view(&Default::default());
        let color = create(TextureFormat::Rgba16Float, half, TextureUsages::COPY_DST);
        let depth = create(TextureFormat::Depth32Float, SIZE, TextureUsages::COPY_DST);
        let transform = buffer(device, 80, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let resolve = Pass::new(
            device,
            &[
                include_str!("../frame.wgsl"),
                layers,
                include_str!("../history.wgsl"),
            ]
            .concat(),
            TextureFormat::Rgba16Float,
            &[
                renderer.uniform.as_entire_binding(),
                transform.as_entire_binding(),
                BindingResource::TextureView(raw),
                BindingResource::TextureView(&color.create_view(&Default::default())),
                BindingResource::TextureView(&depth.create_view(&Default::default())),
                BindingResource::Sampler(sampler),
            ],
        );
        Self {
            output,
            raw: raw.clone(),
            color,
            depth,
            transform,
            resolve,
            previous: None,
            drift: DVec4::ZERO,
        }
    }

    pub fn invalidate(&mut self) {
        self.previous = None;
    }

    pub fn draw(
        &mut self,
        renderer: &Renderer,
        encoder: &mut CommandEncoder,
        terrain: &Ground,
        p: Pose,
        mode: Mode,
        drift: DVec4,
    ) {
        let (last, generation, time, cut) = self.previous.unwrap_or((p, 0, None, 0));
        let dt = match (mode.time, time) {
            (Some(now), Some(old)) => now - old,
            (None, None) => 0.,
            _ => -1.,
        };
        let shape = terrain.body.shape;
        // Both eyes are expressed in body coordinates before subtraction.
        let offset = p.site.ecef(shape) - last.site.ecef(shape);
        // Subtract in f64 before projecting onto each pixel's cloud layer.
        let valid = self.previous.is_some()
            && cut == mode.cut
            && generation == terrain.generation
            && compatible(last, p, dt)
            && offset.length() < 250.
            && p.site.h < 100_000.
            && last.site.h < 100_000.;
        let [right, up, forward] = last.camera();
        let matrix = [
            right.extend(last.focal()),
            up.extend(0.),
            forward.extend(0.),
            offset.extend(valid as u8 as f64),
            drift - self.drift,
        ]
        .map(|v| v.as_vec4().to_array());
        renderer
            .queue
            .write_buffer(&self.transform, 0, bytemuck::bytes_of(&matrix));
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[color(&self.output)],
            ..Default::default()
        });
        self.resolve.draw(&mut pass);
        drop(pass);
        if matches!(mode.probe, Probe::SkipReconstruction) {
            return;
        }
        if matches!(mode.probe, Probe::CloudStats) {
            self.invalidate();
            return;
        }
        self.drift = drift;
        self.previous = Some((p, terrain.generation, mode.time, mode.cut));
        encoder.copy_texture_to_texture(
            if matches!(mode.probe, Probe::HistoryStats) {
                &self.raw
            } else {
                &self.output
            }
            .texture()
            .as_image_copy(),
            self.color.as_image_copy(),
            self.color.size(),
        );
        encoder.copy_texture_to_texture(
            renderer.mesh.depth.texture().as_image_copy(),
            self.depth.as_image_copy(),
            SIZE,
        );
    }
}

#[test]
fn reject_seeks_turns_and_photo_changes() {
    let p = crate::flight::demo(25.);
    assert!(compatible(p, p, 1. / 30.));
    assert!(!compatible(p, p, 0.));
    assert!(!compatible(p, p, -0.001));
    assert!(!compatible(p, p, 2.));
    let mut q = p;
    q.yaw += 0.2;
    assert!(!compatible(p, q, 0.01));
    q = p;
    q.photo.clear = true;
    assert!(!compatible(p, q, 0.01));
}
