use crate::{
    atmosphere,
    geo::*,
    surface::{ORIGIN, Surface as Ground},
    terrain::Mesh,
};
use std::sync::Arc;
use wgpu::util::DeviceExt;
use wgpu::*;
use winit::window::Window;

const FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const SIZE: Extent3d = Extent3d {
    width: WIDTH,
    height: HEIGHT,
    depth_or_array_layers: 1,
};

#[derive(Clone, Copy, Default)]
pub struct Mode {
    pub empty: bool,
    pub grid: bool,
    pub mask: bool,
    pub ground_probe: bool,
    pub coverage: bool,
    pub integrate_sun: bool,
}

struct Pass {
    pipeline: RenderPipeline,
    group: BindGroup,
}
impl Pass {
    fn new(
        device: &Device,
        src: &str,
        format: TextureFormat,
        resources: &[BindingResource],
    ) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: None,
            source: ShaderSource::Wgsl(src.into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let entries: Vec<_> = resources
            .iter()
            .enumerate()
            .map(|(i, r)| BindGroupEntry {
                binding: i as u32,
                resource: r.clone(),
            })
            .collect();
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Self { pipeline, group }
    }
    fn draw(&self, pass: &mut RenderPass) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

struct Display {
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    present: Pass,
}

struct Timer {
    queries: QuerySet,
    resolve: Buffer,
    read: Buffer,
}
pub struct Renderer {
    device: Device,
    queue: Queue,
    texture: Texture,
    view: TextureView,
    uniform: Buffer,
    scene: Pass,
    clouds: Pass,
    layer: TextureView,
    mesh: Mesh,
    display: Option<Display>,
    timer: Option<Timer>,
}

fn buffer(device: &Device, size: u64, usage: BufferUsages) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: None,
        size,
        usage,
        mapped_at_creation: false,
    })
}

fn color(view: &TextureView) -> Option<RenderPassColorAttachment<'_>> {
    Some(RenderPassColorAttachment {
        view,
        resolve_target: None,
        depth_slice: None,
        ops: Operations {
            load: LoadOp::Clear(Color::BLACK),
            store: StoreOp::Store,
        },
    })
}

impl Renderer {
    pub async fn new(window: Option<Arc<Window>>, measure: bool) -> Self {
        let instance = Instance::new(&InstanceDescriptor {
            backends: Backends::METAL,
            ..Default::default()
        });
        let surface = window
            .as_ref()
            .map(|w| instance.create_surface(w.clone()).unwrap());
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                compatible_surface: surface.as_ref(),
                ..Default::default()
            })
            .await
            .expect("Metal adapter unavailable");
        let features = if measure {
            adapter.features() & Features::TIMESTAMP_QUERY
        } else {
            Features::empty()
        };
        eprintln!(
            "{} · {:?} · {WIDTH}×{HEIGHT} · timestamps {}",
            adapter.get_info().name,
            adapter.get_info().backend,
            !features.is_empty()
        );
        let (device, queue) = adapter
            .request_device(&DeviceDescriptor {
                required_features: features,
                ..Default::default()
            })
            .await
            .unwrap();
        let texture = device.create_texture(&TextureDescriptor {
            label: None,
            size: SIZE,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: FORMAT,
            view_formats: &[],
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        });
        let view = texture.create_view(&Default::default());
        let uniform = buffer(&device, 192, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let mesh = Mesh::new(&device, &uniform);
        let texture_map = |width, height, format, mip_level_count, data: &[u8]| {
            device
                .create_texture_with_data(
                    &queue,
                    &TextureDescriptor {
                        label: None,
                        size: Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count,
                        sample_count: 1,
                        dimension: TextureDimension::D2,
                        format,
                        view_formats: &[],
                        usage: TextureUsages::TEXTURE_BINDING,
                    },
                    util::TextureDataOrder::LayerMajor,
                    data,
                )
                .create_view(&Default::default())
        };
        let map = |bytes: &[u8], format, levels| {
            let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            let mut data = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut data).unwrap();
            let channels = match info.color_type {
                png::ColorType::Rgba => 4,
                png::ColorType::Grayscale => 1,
                png::ColorType::GrayscaleAlpha => 2,
                _ => panic!("unsupported map"),
            };
            let mut start = 0;
            for level in 1..levels {
                let w = info.width as usize >> level;
                let h = info.height as usize >> level;
                let end = data.len();
                for y in 0..h {
                    for x in 0..w {
                        let base = start + (4 * y * w + 2 * x) * channels;
                        for c in 0..channels {
                            let sum: u16 = [0, 1, 2 * w, 2 * w + 1]
                                .iter()
                                .map(|i| data[base + i * channels + c] as u16)
                                .sum();
                            data.push(((sum + 2) / 4) as u8);
                        }
                    }
                }
                start = end;
            }
            texture_map(info.width, info.height, format, levels, &data)
        };
        let world = map(include_bytes!("../assets/world.png"), FORMAT, 1);
        let island = map(include_bytes!("../assets/hawaii.png"), FORMAT, 1);
        let basalt = map(
            include_bytes!("../assets/basalt.png"),
            TextureFormat::Rgba8Unorm,
            11,
        );
        let coast = map(
            include_bytes!("../assets/coast.png"),
            TextureFormat::R8Unorm,
            5,
        );
        let slopes = map(
            include_bytes!("../assets/slopes.png"),
            TextureFormat::Rgba8Unorm,
            5,
        );
        let waves = map(
            include_bytes!("../assets/waves.png"),
            TextureFormat::Rg8Unorm,
            10,
        );
        let compare = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::GreaterEqual),
            ..Default::default()
        });
        let repeat = device.create_sampler(&SamplerDescriptor {
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Linear,
            ..Default::default()
        });
        let sun = texture_map(
            atmosphere::WIDTH,
            atmosphere::HEIGHT,
            TextureFormat::Rgba8Unorm,
            1,
            &atmosphere::sunlight(),
        );
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let weather = map(
            include_bytes!("../assets/weather.png"),
            TextureFormat::Rg8Unorm,
            11,
        );
        let layer = device
            .create_texture(&TextureDescriptor {
                label: Some("cloud integrals"),
                size: Extent3d {
                    width: WIDTH / 2,
                    height: HEIGHT / 2,
                    ..SIZE
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba16Float,
                view_formats: &[],
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            })
            .create_view(&Default::default());
        let clouds = Pass::new(
            &device,
            concat!(
                include_str!("frame.wgsl"),
                include_str!("weather.wgsl"),
                include_str!("clouds.wgsl")
            ),
            TextureFormat::Rgba16Float,
            &[
                uniform.as_entire_binding(),
                BindingResource::TextureView(&weather),
                BindingResource::Sampler(&repeat),
                BindingResource::TextureView(&mesh.depth),
            ],
        );
        let scene = Pass::new(
            &device,
            concat!(
                include_str!("frame.wgsl"),
                include_str!("weather.wgsl"),
                include_str!("earth.wgsl")
            ),
            FORMAT,
            &[
                uniform.as_entire_binding(),
                BindingResource::Sampler(&sampler),
                BindingResource::TextureView(&world),
                BindingResource::TextureView(&island),
                BindingResource::TextureView(&sun),
                BindingResource::TextureView(&mesh.normals),
                BindingResource::TextureView(&mesh.depth),
                BindingResource::TextureView(&mesh.contacts),
                BindingResource::TextureView(&mesh.cliffs),
                BindingResource::Sampler(&compare),
                BindingResource::TextureView(&basalt),
                BindingResource::TextureView(&coast),
                BindingResource::Sampler(&repeat),
                BindingResource::TextureView(&slopes),
                BindingResource::TextureView(&waves),
                BindingResource::TextureView(&weather),
                BindingResource::TextureView(&layer),
            ],
        );
        let display = surface.map(|surface| {
            let size = window.unwrap().inner_size();
            let mut config = surface
                .get_default_config(&adapter, size.width.max(1), size.height.max(1))
                .unwrap();
            config.format = surface
                .get_capabilities(&adapter)
                .formats
                .into_iter()
                .find(TextureFormat::is_srgb)
                .unwrap();
            config.present_mode = PresentMode::AutoVsync;
            surface.configure(&device, &config);
            let sampler = device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            });
            let present = Pass::new(
                &device,
                include_str!("present.wgsl"),
                config.format,
                &[
                    BindingResource::TextureView(&view),
                    BindingResource::Sampler(&sampler),
                ],
            );
            Display {
                surface,
                config,
                present,
            }
        });
        let timer = (!features.is_empty()).then(|| Timer {
            queries: device.create_query_set(&QuerySetDescriptor {
                label: None,
                ty: QueryType::Timestamp,
                count: 2,
            }),
            resolve: buffer(
                &device,
                16,
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            read: buffer(&device, 16, BufferUsages::COPY_DST | BufferUsages::MAP_READ),
        });
        Self {
            device,
            queue,
            texture,
            view,
            uniform,
            scene,
            clouds,
            layer,
            mesh,
            display,
            timer,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some(d) = &mut self.display
            && width > 0
            && height > 0
        {
            d.config.width = width;
            d.config.height = height;
            d.surface.configure(&self.device, &d.config);
        }
    }

    pub fn draw(&self, earth: Earth, pose: Pose, mode: Mode, terrain: &Ground) {
        let [right, up, forward] = pose.camera();
        let scale = (pose.photo.hfov.to_radians() / 2.).tan();
        let eye = pose.site.ecef(earth) / earth.a;
        let qz = (earth.a / earth.b).powi(2);
        let g = eye * bevy_math::DVec3::new(1., 1., qz);
        let offset = pose.site.ecef(earth) - ORIGIN.ecef(earth);
        let summit = ORIGIN.enu()[2];
        let shadows = earth == WGS84
            && !mode.mask
            && !mode.coverage
            && terrain.level >= 14
            && offset.length() < 5500.;
        let x = bevy_math::DVec3::Z
            .cross(pose.sun)
            .try_normalize()
            .unwrap_or(bevy_math::DVec3::X);
        let y = pose.sun.cross(x);
        let snap = |axis: bevy_math::DVec3| {
            let cell = 16. / crate::terrain::NEAR_SIZE as f64;
            axis.extend(offset.dot(axis).rem_euclid(cell))
        };
        let frame = [
            g.extend(eye.dot(g) - 1.),
            (right * scale).extend(qz),
            (up * scale).extend(mode.grid as u8 as f64),
            forward.extend(if mode.ground_probe {
                3.
            } else if mode.coverage {
                2.
            } else if mode.mask {
                1.
            } else if mode.integrate_sun {
                -1.
            } else {
                0.
            }),
            pose.sun.extend(earth.a),
            offset.extend(scale),
            snap(x),
            snap(y),
            summit.extend(shadows as u8 as f64),
            pose.site
                .ecef(earth)
                .rem_euclid(bevy_math::DVec3::splat(1024.))
                .extend(0.),
            (pose.site.ecef(earth) - crate::terrain::mesh_origin(pose.site, terrain.ground))
                .extend(0.),
            bevy_math::DVec4::new(
                (earth == WGS84 && !pose.photo.clear) as u8 as f64,
                pose.photo.ev.exp2(),
                0.,
                0.,
            ),
        ]
        .map(|v| v.as_vec4().to_array());
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&frame));

        let mut encoder = self.device.create_command_encoder(&Default::default());
        if !mode.empty {
            self.mesh.draw(
                &mut encoder,
                &self.queue,
                pose,
                (!mode.mask && earth == WGS84).then_some(terrain),
                shadows,
                self.timer.as_ref().map(|t| &t.queries),
            );
            if !mode.mask && !mode.coverage && !mode.ground_probe {
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    color_attachments: &[color(&self.layer)],
                    ..Default::default()
                });
                self.clouds.draw(&mut pass);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[color(&self.view)],
                timestamp_writes: self.timer.as_ref().map(|t| RenderPassTimestampWrites {
                    query_set: &t.queries,
                    beginning_of_pass_write_index: mode.empty.then_some(0),
                    end_of_pass_write_index: Some(1),
                }),
                ..Default::default()
            });
            if !mode.empty {
                self.scene.draw(&mut pass);
            }
        }
        if let Some(t) = &self.timer {
            encoder.resolve_query_set(&t.queries, 0..2, &t.resolve, 0);
            encoder.copy_buffer_to_buffer(&t.resolve, 0, &t.read, 0, 16);
        }
        if let Some(d) = &self.display {
            let surface = match d.surface.get_current_texture() {
                Ok(s) => s,
                Err(SurfaceError::Lost | SurfaceError::Outdated) => {
                    d.surface.configure(&self.device, &d.config);
                    return;
                }
                Err(SurfaceError::Timeout) => return,
                Err(e) => panic!("surface: {e}"),
            };
            let view = surface.texture.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[color(&view)],
                ..Default::default()
            });
            let (w, h) = (d.config.width as f32, d.config.height as f32);
            let scale = (w / WIDTH as f32).min(h / HEIGHT as f32);
            let (vw, vh) = (WIDTH as f32 * scale, HEIGHT as f32 * scale);
            pass.set_viewport((w - vw) * 0.5, (h - vh) * 0.5, vw, vh, 0., 1.);
            d.present.draw(&mut pass);
            drop(pass);
            self.queue.submit([encoder.finish()]);
            surface.present();
        } else {
            self.queue.submit([encoder.finish()]);
        }
    }

    fn read(&self, b: &Buffer) -> Vec<u8> {
        b.slice(..).map_async(MapMode::Read, |r| r.unwrap());
        self.device.poll(PollType::Wait).unwrap();
        let data = b.slice(..).get_mapped_range().to_vec();
        b.unmap();
        data
    }
    pub fn metal_bytes(&self) -> u64 {
        // SAFETY: borrow only for the read-only MTLDevice query. The
        // wgpu device retains ownership and outlives the HAL guard.
        let metal = unsafe { self.device.as_hal::<wgpu::hal::api::Metal>() }.unwrap();
        metal.raw_device().lock().current_allocated_size()
    }

    pub fn finish_ms(&self) -> Option<f64> {
        if let Some(t) = &self.timer {
            let data = self.read(&t.read);
            let start = u64::from_ne_bytes(data[..8].try_into().unwrap());
            let end = u64::from_ne_bytes(data[8..].try_into().unwrap());
            return end
                .checked_sub(start)
                .map(|ticks| ticks as f64 * self.queue.get_timestamp_period() as f64 / 1e6);
        }
        self.device.poll(PollType::Wait).unwrap();
        None
    }
    pub fn pixels(&self) -> Vec<u8> {
        let b = buffer(
            &self.device,
            (WIDTH * HEIGHT * 4) as u64,
            BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        );
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &b,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 4),
                    rows_per_image: None,
                },
            },
            SIZE,
        );
        self.queue.submit([encoder.finish()]);
        self.read(&b)
    }
}
