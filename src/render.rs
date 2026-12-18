mod aerial;
mod cloud;
pub use cloud::CloudMode;
mod mapped;
mod pages;
use crate::{atmosphere, geo::*, planet::*, surface::Surface as Ground, terrain::Mesh};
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
    pub time: Option<f64>,
    pub cut: u64,
    pub probe: Probe,
    pub grid: bool,
    pub wire: bool,
    pub base_image: bool,
    pub no_imagery: bool,
    pub no_shadows: bool,
    pub mask: bool,
    pub ground_probe: bool,
    pub disc_probe: Option<bevy_math::DVec3>,
    pub coverage: bool,
    pub integrate_sun: bool,
}

/// Offline diagnostics only. Values are shared with the mapped shaders.
#[derive(Clone, Copy, Default)]
#[repr(u8)]
pub enum Probe {
    #[default]
    Off,
    Opacity,
    Reference,
    SkipReconstruction,
    LegacyJitter,
    Bilinear,
    NoDither,
    Stratified,
    ReferenceColor,
    CloudStats,
    HistoryStats,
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
        Self::with_targets(device, src, &[Some(format.into())], resources)
    }
    fn with_targets(
        device: &Device,
        src: &str,
        targets: &[Option<ColorTargetState>],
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
                targets,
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
    last: std::cell::Cell<Option<SubmissionIndex>>,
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
    scene: std::cell::RefCell<Option<Scene>>,
    sunlight: std::cell::RefCell<atmosphere::Lookup>,
    mesh: Mesh,
    display: Option<Display>,
    timer: Option<Timer>,
    /// Full-resolution cloud quadrature for offline comparisons only.
    pub reference_samples: Option<u32>,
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

struct Scene {
    body: BodyDefinition,
    pages: Option<pages::Pages>,
    surface: Pass,
    clouds: Option<(Pass, TextureView)>,
    history: Option<cloud::History>,
    sunlight: Option<TextureView>,
    aerial: Option<aerial::Aerial>,
}

impl Renderer {
    fn texture_map(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
        mip_level_count: u32,
        data: &[u8],
    ) -> TextureView {
        self.device
            .create_texture_with_data(
                &self.queue,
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
    }
}

impl Scene {
    fn new(renderer: &Renderer, body: BodyDefinition) -> Self {
        let Renderer {
            device,
            uniform,
            mesh,
            ..
        } = renderer;
        let compare = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::GreaterEqual),
            ..Default::default()
        });
        let sampler = || {
            device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Linear,
                ..Default::default()
            })
        };

        let mut shader =
            concat!(include_str!("frame.wgsl"), include_str!("compose.wgsl")).to_owned();
        let [low, high] = body.environment.clouds_km.unwrap_or([0., 0.]);
        let layers = format!(
            "const CLOUD_LOW: f32={low:?}; const CLOUD_HIGH: f32={high:?}; const CLOUD_MID: f32={:?};\n",
            (low + high) * 0.5
        );
        shader.push_str(&layers);
        let sun = body.environment.atmosphere.map(|atmosphere| {
            shader.push_str(&atmosphere.shader(crate::earth::options().air_mode));
            shader.push_str(include_str!("air.wgsl"));
            renderer.texture_map(
                atmosphere::WIDTH,
                atmosphere::HEIGHT,
                TextureFormat::Rgba16Float,
                1,
                renderer.sunlight.borrow_mut().get(body.shape, atmosphere),
            )
        });
        if !matches!(body.material, Material::Mapped { .. }) {
            shader.push_str(include_str!("regolith.wgsl"));
            let mut bindings = vec![
                uniform.as_entire_binding(),
                BindingResource::TextureView(&mesh.normals),
                BindingResource::TextureView(&mesh.depth),
                BindingResource::TextureView(&mesh.contacts),
                BindingResource::TextureView(&mesh.cliffs),
                BindingResource::Sampler(&compare),
            ];
            let linear;
            if let Some(ref sun) = sun {
                linear = sampler();
                shader.push_str(
                    "@group(0) @binding(6) var sunlight: texture_2d<f32>;
                    @group(0) @binding(7) var linear_sampler: sampler;",
                );
                bindings.extend([
                    BindingResource::TextureView(sun),
                    BindingResource::Sampler(&linear),
                ]);
            } else {
                shader.push_str("fn sun_filter(h:f32,mu:f32)->vec3f{return vec3f(1.);}
                    fn air(ray:vec3f,qr:vec3f,a:f32,b:f32,end:f32,hit:bool,source:vec3f,cloud:vec4f)->vec3f{return source;}");
            }
            return Self {
                body,
                surface: Pass::new(device, &shader, FORMAT, &bindings),
                clouds: None,
                history: None,
                sunlight: sun,
                aerial: None,
                pages: None,
            };
        }
        Self::mapped(
            renderer,
            body,
            &shader,
            &layers,
            sun.expect("mapped material requires sunlight"),
            sampler(),
            compare,
        )
    }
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
                required_features: features | Features::SHADER_PRIMITIVE_INDEX,
                required_limits: Limits {
                    max_sampled_textures_per_shader_stage: 21,
                    ..Default::default()
                },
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
        let uniform = buffer(&device, 272, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let mesh = Mesh::new(&device, &uniform);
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
            // Start the compositor while installed assets are decoded. This
            // clear is never counted as the first scene presentation.
            if let Ok(loading) = surface.get_current_texture() {
                let target = loading.texture.create_view(&Default::default());
                let mut encoder = device.create_command_encoder(&Default::default());
                drop(encoder.begin_render_pass(&RenderPassDescriptor {
                    color_attachments: &[color(&target)],
                    ..Default::default()
                }));
                queue.submit([encoder.finish()]);
                loading.present();
                crate::startup::mark("loading_clear");
            }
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
                last: Default::default(),
            }
        });
        let timer = (!features.is_empty()).then(|| Timer {
            queries: device.create_query_set(&QuerySetDescriptor {
                label: None,
                ty: QueryType::Timestamp,
                count: 5,
            }),
            resolve: buffer(
                &device,
                40,
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            read: buffer(&device, 40, BufferUsages::COPY_DST | BufferUsages::MAP_READ),
        });
        Self {
            device,
            queue,
            texture,
            view,
            uniform,
            scene: Default::default(),
            sunlight: Default::default(),
            mesh,
            display,
            timer,
            reference_samples: None,
        }
    }

    /// Active GPU resources and number of daylight transport draws.
    pub fn air_stats(&self) -> (bool, Option<u64>) {
        let active = self.scene.borrow();
        let scene = active.as_ref().expect("draw before inspecting resources");
        (
            scene.sunlight.is_some(),
            scene.aerial.as_ref().map(|a| a.updates),
        )
    }

    pub fn clouds_allocated(&self) -> bool {
        self.scene
            .borrow()
            .as_ref()
            .is_some_and(|scene| scene.clouds.is_some())
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some(d) = &mut self.display
            && width > 0
            && height > 0
            && (width, height) != (d.config.width, d.config.height)
        {
            d.config.width = width;
            d.config.height = height;
            d.surface.configure(&self.device, &d.config);
        }
    }

    pub fn image_at(&self, site: Site) -> Option<String> {
        self.scene
            .borrow()
            .as_ref()?
            .pages
            .as_ref()
            .map(|p| p.image_at(site))
    }
    pub fn imagery(&self) -> Option<pages::Status> {
        self.scene
            .borrow()
            .as_ref()?
            .pages
            .as_ref()
            .map(|p| p.status.clone())
    }

    // Compile and upload installed resources before advancing playback. Do
    // not wait for streamed data, or advance the simulation during warmup.
    pub fn prepare(&self, body: BodyDefinition) {
        *self.scene.borrow_mut() = Some(Scene::new(self, body));
        self.queue.submit([]);
        self.device.poll(PollType::Wait).unwrap();
        crate::startup::mark("upload_complete");
    }
    pub fn draw(&self, pose: Pose, mode: Mode, terrain: &Ground) {
        let body = terrain.body;
        let shape = body.shape;
        let view = BodyView::new(body, pose, terrain.ground);
        let mut active = self.scene.borrow_mut();
        if active.as_ref().is_none_or(|s| s.body != body) {
            *active = Some(Scene::new(self, body));
        }
        let scene = active.as_mut().unwrap();
        if let Some(pages) = &mut scene.pages {
            pages.update(&self.queue, pose, terrain, mode.base_image)
        }
        let [right, up, forward] = pose.camera();
        let scale = (pose.photo.hfov.to_radians() / 2.).tan();
        let eye = pose.site.ecef(shape) / shape.a;
        let qz = (shape.a / shape.b).powi(2);
        let g = eye * bevy_math::DVec3::new(1., 1., qz);
        let fixed = pose.site.ecef(shape);
        let (offset, summit) = match body.material {
            Material::Mapped { origin } => (fixed - origin.ecef(shape), origin.enu()[2]),
            _ => (fixed - bevy_math::DVec3::X * shape.a, pose.site.enu()[2]),
        };
        let x = bevy_math::DVec3::Z
            .cross(pose.sun)
            .try_normalize()
            .unwrap_or(bevy_math::DVec3::X);
        let y = pose.sun.cross(x);
        let region = terrain.region();
        let clearance = pose.site.h - terrain.ground;
        let mountain = terrain.wide_shadows(pose.site);
        let shadow_origin = if mountain {
            // Snap the light projection in body-fixed metres. Keep the
            // shadow map centred on the ground, even above the peaks.
            let ground = Site {
                h: terrain.ground,
                ..pose.site
            }
            .ecef(shape);
            let texel = 2. * crate::terrain::MOUNTAIN_SPAN / 2048.;
            let snap = |axis: bevy_math::DVec3| axis * ground.dot(axis).rem_euclid(texel);
            fixed - ground + snap(x) + snap(y)
        } else if offset.length() < 5500. {
            offset
        } else {
            fixed - view.origin
        };
        let shadows = !body.analytic()
            && !mode.no_shadows
            && !mode.wire
            && !mode.mask
            && !mode.coverage
            && (mountain
                || ((terrain.level >= 14 || clearance < crate::rocks::REACH) && clearance < 5500.));
        let snap = |axis: bevy_math::DVec3| {
            let cell = 16. / crate::terrain::NEAR_SIZE as f64;
            axis.extend(shadow_origin.dot(axis).rem_euclid(cell))
        };
        // Flight resolved the light once, before mesh selection and shadow culling.
        let light = pose.sun;
        let transport = if scene.aerial.is_some()
            && crate::earth::options().cloud_mode.balanced()
            && crate::earth::options().air_mode != atmosphere::Mode::March
        {
            let height_km = (eye.dot(g).sqrt() - 1.) * shape.a * 0.001;
            body.environment
                .atmosphere
                .unwrap()
                .daylight_weight(height_km, g.normalize().dot(light))
        } else {
            0.
        };
        let options = crate::earth::options();
        let weather =
            if scene.clouds.is_some() || (options.water && body.environment.water_m.is_some()) {
                let seconds = if options.fixed_weather || options.legacy_weather {
                    0.
                } else {
                    mode.time.unwrap_or_default()
                };
                crate::weather::Weather::at(seconds, crate::weather::SEED)
            } else {
                Default::default()
            };
        let frame = [
            g.extend(eye.dot(g) - 1.),
            (right * scale).extend(qz),
            (up * scale).extend(mode.grid as u8 as f64),
            forward.extend(if mode.wire {
                5.
            } else if mode.disc_probe.is_some() {
                4.
            } else if mode.ground_probe {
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
            light.extend(shape.a),
            offset.extend(scale),
            snap(x),
            snap(y),
            summit.extend(shadows as u8 as f64),
            mode.disc_probe
                .map_or_else(
                    || fixed.rem_euclid(bevy_math::DVec3::splat(1024.)),
                    |point| point - fixed,
                )
                .extend(transport),
            (fixed - view.origin).extend(if mode.no_imagery {
                2.
            } else {
                mode.base_image as u8 as f64
            }),
            bevy_math::DVec4::new(
                (scene.clouds.is_some() && !pose.photo.clear) as u8 as f64,
                pose.photo.ev.exp2(),
                if matches!(body.material, Material::Mapped { .. })
                    && (!options.water || body.environment.water_m.is_none())
                {
                    -1.
                } else {
                    body.analytic() as u8 as f64
                },
                mode.probe as u8 as f64,
            ),
            shadow_origin.extend(
                (body.environment.clouds_km.is_some()
                    && crate::earth::options().cloud_mode.balanced()) as u8 as f64,
            ),
            bevy_math::DVec4::from_array(region.map_or([0.; 4], |r| r.bounds)),
            bevy_math::DVec4::new(
                region.map_or(0., |r| r.fade),
                if mountain {
                    crate::terrain::MOUNTAIN_SPAN
                } else {
                    2200.
                },
                if mountain {
                    crate::terrain::MOUNTAIN_DEPTH
                } else {
                    8192.
                },
                clearance,
            ),
            weather.drift,
            weather.wind,
        ]
        .map(|v| v.as_vec4().to_array());
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&frame));

        let mut encoder = self.device.create_command_encoder(&Default::default());
        if !mode.empty {
            self.mesh.draw(
                &mut encoder,
                &self.queue,
                &view,
                (!mode.mask && !body.analytic()).then_some(terrain),
                shadows.then_some((fixed - shadow_origin, mountain)),
                self.timer.as_ref().map(|t| &t.queries),
            );
            if transport > 0.
                && let Some(aerial) = &mut scene.aerial
            {
                aerial.draw(&mut encoder, frame[0], frame[4], frame[3][3] < 0.);
            }
            if !mode.mask
                && !mode.coverage
                && mode.disc_probe.is_none()
                && !mode.ground_probe
                && !pose.photo.clear
                && let Some((clouds, layer)) = &scene.clouds
            {
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    color_attachments: &[color(layer)],
                    timestamp_writes: self.timer.as_ref().map(|t| RenderPassTimestampWrites {
                        query_set: &t.queries,
                        beginning_of_pass_write_index: Some(2),
                        end_of_pass_write_index: Some(3),
                    }),
                    ..Default::default()
                });
                clouds.draw(&mut pass);
                drop(pass);
                if let Some(history) = &mut scene.history {
                    history.draw(self, &mut encoder, terrain, pose, mode, weather.drift);
                }
            } else if let Some(history) = &mut scene.history {
                history.invalidate();
            }
        } else if let Some(history) = &mut scene.history {
            history.invalidate();
        }
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[color(&self.view)],
                timestamp_writes: self.timer.as_ref().map(|t| RenderPassTimestampWrites {
                    query_set: &t.queries,
                    beginning_of_pass_write_index: Some(if mode.empty { 0 } else { 4 }),
                    end_of_pass_write_index: Some(1),
                }),
                ..Default::default()
            });
            if !mode.empty {
                scene.surface.draw(&mut pass);
            }
        }
        if let Some(t) = &self.timer {
            encoder.resolve_query_set(&t.queries, 0..5, &t.resolve, 0);
            encoder.copy_buffer_to_buffer(&t.resolve, 0, &t.read, 0, 40);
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
            let viewport = Viewport::new(d.config.width, d.config.height);
            let [x, y] = viewport.origin.as_vec2().to_array();
            let [w, h] = viewport.size.as_vec2().to_array();
            pass.set_viewport(x, y, w, h, 0., 1.);
            d.present.draw(&mut pass);
            drop(pass);
            let submitted = self.queue.submit([encoder.finish()]);
            surface.present();
            crate::startup::first_present();
            // Before vsync starts throttling drawables the driver can queue
            // dozens of frames. Keep one frame of overlap with the CPU.
            if let Some(previous) = d.last.replace(Some(submitted)) {
                self.device.poll(PollType::wait_for(previous)).unwrap();
            }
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
        self.finish_passes().map(|ms| ms[0])
    }
    // Total, cloud integral and fused surface/reconstruction. The latter
    // two are meaningful only when all three render passes were issued.
    pub fn finish_passes(&self) -> Option<[f64; 3]> {
        let Some(t) = &self.timer else {
            self.device.poll(PollType::Wait).unwrap();
            return None;
        };
        let data = self.read(&t.read);
        let tick = |i: usize| u64::from_ne_bytes(data[i * 8..i * 8 + 8].try_into().unwrap());
        let ms = |i, j| {
            tick(j).saturating_sub(tick(i)) as f64 * self.queue.get_timestamp_period() as f64 / 1e6
        };
        Some([ms(0, 1), ms(2, 3), ms(4, 1)])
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
