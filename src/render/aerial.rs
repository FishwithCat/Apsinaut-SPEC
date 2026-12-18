//! Daylight optical transport in ellipsoid-scaled path coordinates. One
//! table per mapped scene. Only uniforms used by transport.wgsl invalidate it.
use super::*;

pub(super) struct Aerial {
    pub updates: u64,
    last: Option<([f32; 4], [f32; 4], bool)>,
    integrate: Pass,
    targets: [TextureView; 3],
    pub table: TextureView,
}

impl Aerial {
    pub fn new(
        renderer: &Renderer,
        body: BodyDefinition,
        sun: &TextureView,
        sampler: &Sampler,
    ) -> Self {
        let device = &renderer.device;
        let air = body.environment.atmosphere.expect("mapped atmosphere");
        let format = TextureFormat::Rgba16Float;
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("aerial transport"),
            size: Extent3d {
                width: 192,
                height: 128,
                depth_or_array_layers: 3,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let targets = std::array::from_fn(|i| {
            texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                base_array_layer: i as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        });
        let integrate = Pass::with_targets(
            device,
            &[
                include_str!("../frame.wgsl"),
                &air.shader(crate::earth::options().air_mode),
                include_str!("../transport.wgsl"),
            ]
            .concat(),
            &[
                Some(format.into()),
                Some(format.into()),
                Some(format.into()),
            ],
            &[
                renderer.uniform.as_entire_binding(),
                BindingResource::TextureView(sun),
                BindingResource::Sampler(sampler),
            ],
        );
        Self {
            updates: 0,
            last: None,
            integrate,
            targets,
            table: texture.create_view(&Default::default()),
        }
    }

    pub fn draw(
        &mut self,
        encoder: &mut CommandEncoder,
        eye: [f32; 4],
        sun: [f32; 4],
        direct: bool,
    ) {
        let key = (eye, sun, direct);
        if self.last == Some(key) && crate::earth::options().air_mode != atmosphere::Mode::Refresh {
            return;
        }
        self.last = Some(key);
        self.updates += 1;
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &self.targets.each_ref().map(color),
            ..Default::default()
        });
        self.integrate.draw(&mut pass);
    }
}
