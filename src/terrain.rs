use crate::{
    geo::*,
    planet::BodyView,
    rocks,
    surface::Surface,
    tiles::{Key, POINTS, indices},
};
use bevy_math::DVec3;
use rustc_hash::FxHashMap as HashMap;
use std::cell::RefCell;
use wgpu::{util::DeviceExt, *};

pub const MOUNTAIN_SPAN: f64 = 22000.;
pub const MOUNTAIN_DEPTH: f64 = 80000.;
pub const NEAR_SIZE: u32 = 1536;
const MAX_ROCKS: usize = 16384;

// Keep two complete cuts so a moving frustum need not flush every
// resident vertex as soon as new shadow casters enter the view.
const SLOTS: usize = 2 * (6 + 3 * crate::surface::SPLITS);
const TILE_BYTES: u64 = (POINTS * 16) as u64;

// All tiles use the same origin so two copies of a shared vertex round
// identically. Rebase in f64, keeping the final eye correction small.
pub fn mesh_origin(shape: Ellipsoid, site: Site, ground: f64) -> DVec3 {
    // Near the ground preserve centimetre-scale features. Once airborne,
    // allow a few AGLs of travel per cell. At 500 m AGL the maximum
    // half-cell is 512 m, well below a pixel of f32 round-off at that range.
    let clearance = (site.h - ground).max(1.);
    // Once airborne keep the grid on the surface under the observer.
    // A vertical climb then changes the eye uniform, not every vertex.
    // At 512 m AGL a 32 km cell adds <2 mm of f32 rounding per
    // coordinate. Keep the surface anchor through orbital transitions.
    if clearance >= 512. {
        let cell = 32768.;
        return (Site { h: ground, ..site }.ecef(shape) / cell).round() * cell;
    }
    let exponent = (clearance.log2().floor() as i32 + 2).clamp(4, 12);
    let cell = 2f64.powi(exponent);
    (site.ecef(shape) / cell).round() * cell
}

#[derive(Default)]
struct VertexCache {
    origin: DVec3,
    slots: HashMap<Key, usize>,
    generation: u64,
    next: usize,
    changed: Vec<Key>,
    contact_dirty: bool,
}

impl VertexCache {
    // Append newly visible tiles in one contiguous upload. A new cell or
    // capacity miss invalidates all slots, including off-screen casters.
    fn prepare(&mut self, generation: u64, origin: DVec3, tiles: &[(Key, usize)]) -> Vec<Key> {
        if self.origin != origin || self.generation != generation {
            self.generation = generation;
            self.origin = origin;
            self.slots.clear();
            self.next = 0;
        }
        let mut fresh: Vec<_> = tiles
            .iter()
            .map(|&(k, _)| k)
            .filter(|k| !self.slots.contains_key(k))
            .collect();
        if self.next + fresh.len() > SLOTS {
            self.next = 0;
            self.slots.clear();
            fresh = tiles.iter().map(|&(k, _)| k).collect();
        }
        for &k in &fresh {
            self.slots.insert(k, self.next);
            self.next += 1;
        }
        fresh
    }
}

struct Pipeline {
    pipeline: RenderPipeline,
    group: BindGroup,
}

impl Pipeline {
    fn bind(&self, pass: &mut RenderPass) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
    }
}

// All passes share the same camera-relative geometry and reverse Z.
pub struct Mesh {
    terrain: Pipeline,
    shadow: Pipeline,
    stone: Pipeline,
    stone_shadow: Pipeline,
    vertices: Buffer,
    cache: RefCell<VertexCache>,
    terrain_indices: Buffer,
    patterns: [std::ops::Range<u32>; 16],
    stone_vertices: Buffer,
    stone_indices: Buffer,
    stone_count: u32,
    index_count: u32,
    instances: Buffer,
    field: RefCell<rocks::Field>,
    pub normals: TextureView,
    pub depth: TextureView,
    pub contacts: TextureView,
    pub cliffs: TextureView,
}

impl Mesh {
    pub fn new(device: &Device, uniform: &Buffer) -> Self {
        let texture = |format, width, height| {
            device
                .create_texture(&TextureDescriptor {
                    label: None,
                    size: Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    view_formats: &[],
                    usage: TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_SRC,
                })
                .create_view(&Default::default())
        };
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("cube terrain"),
            source: ShaderSource::Wgsl(
                concat!(include_str!("frame.wgsl"), include_str!("terrain.wgsl")).into(),
            ),
        });
        let vertices = device.create_buffer(&BufferDescriptor {
            label: Some("terrain vertices"),
            size: SLOTS as u64 * TILE_BYTES,
            usage: BufferUsages::COPY_DST | BufferUsages::VERTEX | BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let mut faces_by_mask = Vec::new();
        // The fragment stage indexes one fixed-size range per stitch mask
        // using the primitive number within this indexed draw.
        const TRIANGLES: usize = 2 * crate::tiles::N.pow(2);
        const { assert!(TRIANGLES == 2048 && POINTS == 1089) };
        let mut triangles = vec![[0u32; 4]; 16 * TRIANGLES];
        let patterns = std::array::from_fn(|mask| {
            let begin = faces_by_mask.len() as u32;
            let faces = indices(mask);
            for (i, tri) in faces.as_chunks::<3>().0.iter().enumerate() {
                triangles[mask * TRIANGLES + i][..3].copy_from_slice(tri);
            }
            faces_by_mask.extend(faces.into_iter().map(|i| i as u16));
            begin..faces_by_mask.len() as u32
        });
        let face_indices = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("stitch triangles"),
            usage: BufferUsages::STORAGE,
            contents: bytemuck::cast_slice(&triangles),
        });
        let pipeline = |name: &str, shadow: bool, instanced: bool| {
            let buffers = [
                VertexBufferLayout {
                    array_stride: 16,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &vertex_attr_array![0 => Float32x4],
                },
                VertexBufferLayout {
                    array_stride: 32,
                    step_mode: VertexStepMode::Instance,
                    attributes: &vertex_attr_array![1 => Float32x4, 2 => Float32x4],
                },
            ];
            let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(name),
                layout: None,
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    buffers: &buffers[..if instanced { 2 } else { 1 }],
                },
                fragment: (!shadow).then_some(FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(TextureFormat::Rgba8Unorm.into())],
                }),
                primitive: Default::default(),
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::Greater,
                    stencil: Default::default(),
                    bias: if shadow {
                        DepthBiasState {
                            constant: -1,
                            slope_scale: -1.1,
                            clamp: 0.,
                        }
                    } else {
                        Default::default()
                    },
                }),
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
            let group = device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: vertices.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: face_indices.as_entire_binding(),
                    },
                ][..if shadow { 1 } else { 3 }],
            });
            Pipeline { pipeline, group }
        };
        let upload = |usage, contents: &[u8]| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: None,
                usage,
                contents,
            })
        };
        let stream = |size| {
            device.create_buffer(&BufferDescriptor {
                label: Some("camera-relative geometry"),
                size,
                usage: BufferUsages::COPY_DST | BufferUsages::VERTEX,
                mapped_at_creation: false,
            })
        };
        let (mut stones, mut faces) = rocks::shape();
        let stone_count = faces.len() as u32;
        rocks::add_tuft(&mut stones, &mut faces);
        Self {
            terrain: pipeline("vs", false, false),
            shadow: pipeline("shadow", true, false),
            stone: pipeline("stone", false, true),
            stone_shadow: pipeline("stone_shadow", true, true),
            vertices,
            cache: RefCell::default(),
            terrain_indices: upload(BufferUsages::INDEX, bytemuck::cast_slice(&faces_by_mask)),
            patterns,
            stone_vertices: upload(BufferUsages::VERTEX, bytemuck::cast_slice(&stones)),
            stone_indices: upload(BufferUsages::INDEX, bytemuck::cast_slice(&faces)),
            stone_count,
            index_count: faces.len() as u32,
            field: RefCell::default(),
            instances: stream((MAX_ROCKS * 32) as u64),
            normals: texture(TextureFormat::Rgba8Unorm, WIDTH, HEIGHT),
            depth: texture(TextureFormat::Depth32Float, WIDTH, HEIGHT),
            contacts: texture(TextureFormat::Depth32Float, NEAR_SIZE, NEAR_SIZE),
            cliffs: texture(TextureFormat::Depth32Float, 2048, 2048),
        }
    }

    pub fn draw(
        &self,
        encoder: &mut CommandEncoder,
        queue: &Queue,
        view: &BodyView,
        terrain: Option<&Surface>,
        shadow_anchor: Option<(DVec3, bool)>,
        timer: Option<&QuerySet>,
    ) {
        let shadows = shadow_anchor.is_some();
        let mut cache = self.cache.borrow_mut();
        let mut instances = Vec::new();
        let mut tiles = Vec::new();
        let mut visible = 0;
        let pose = view.pose;
        let eye = pose.site.ecef(view.body.shape);
        if let Some(surface) = terrain {
            tiles.extend_from_slice(&surface.visible);
            visible = tiles.len();
            if let Some(anchor) = shadow_anchor {
                tiles.extend(surface.casters.iter().copied().filter(|&(k, _)| {
                    surface.casts_far(k, anchor, pose.sun)
                        || (k.level >= 17 && surface.casts_contact(k, eye, pose.sun))
                }));
            }

            // Invalidate exactly the moving contact patch, including
            // its final return to the original static vertices.
            while let Some(k) = cache.changed.pop() {
                cache.slots.remove(&k);
            }
            for k in surface.changing() {
                cache.slots.remove(&k);
                cache.changed.push(k);
            }
            let fresh = cache.prepare(surface.generation, view.origin, &tiles);
            if let Some(size) = BufferSize::new(fresh.len() as u64 * TILE_BYTES) {
                let offset = cache.slots[&fresh[0]] as u64 * TILE_BYTES;
                let mut upload = queue
                    .write_buffer_with(&self.vertices, offset, size)
                    .unwrap();
                let stream: &mut [[f32; 4]] = bytemuck::cast_slice_mut(&mut upload);
                for (chunk, &k) in stream.as_chunks_mut::<POINTS>().0.iter_mut().zip(&fresh) {
                    let tile = surface.tile(k);
                    for ((out, p), &ao) in chunk.iter_mut().zip(&tile.points).zip(&tile.visibility)
                    {
                        *out = (*p - cache.origin).as_vec3().extend(ao).to_array();
                    }
                }
            }
            if shadows {
                instances = self.field.borrow_mut().instances(surface, pose.site);
                debug_assert!(instances.len() <= MAX_ROCKS);
                instances.truncate(MAX_ROCKS);
            }
        }
        if !instances.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        }
        // 0 = rock/contact map, 1 = crater map, 2 = camera G-buffer.
        // A fully empty near cascade stays clear until another caster
        // enters it. Clear once on exit to avoid sampling stale depths.
        let first = if shadows {
            let occupied = !instances.is_empty()
                || tiles.iter().any(|&(k, _)| {
                    k.level >= 17 && terrain.unwrap().casts_contact(k, eye, pose.sun)
                });
            let clear = cache.contact_dirty;
            cache.contact_dirty = occupied;
            u32::from(!occupied && !clear)
        } else {
            2
        };
        for layer in first..=2 {
            let camera = layer == 2;
            let target = [&self.contacts, &self.cliffs, &self.depth][layer as usize];
            let colors = [Some(RenderPassColorAttachment {
                view: &self.normals,
                resolve_target: None,
                depth_slice: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })];
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                timestamp_writes: timer.filter(|_| layer == first).map(|query_set| {
                    RenderPassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: None,
                    }
                }),
                color_attachments: if camera { &colors } else { &[] },
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: target,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(0.),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if camera {
                self.terrain.bind(&mut pass)
            } else {
                self.shadow.bind(&mut pass)
            }
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.terrain_indices.slice(..), IndexFormat::Uint16);
            for (i, &(k, mask)) in tiles.iter().enumerate() {
                if camera && i >= visible {
                    break;
                }
                if (layer == 0
                    && (k.level < 17
                        || !terrain.is_some_and(|s| s.casts_contact(k, eye, pose.sun))))
                    || (layer == 1
                        && (k.level < if shadow_anchor.unwrap().1 { 8 } else { 11 }
                            || !terrain
                                .unwrap()
                                .casts_far(k, shadow_anchor.unwrap(), pose.sun)))
                {
                    continue;
                }
                let instance = if camera { mask as u32 } else { layer };
                pass.draw_indexed(
                    self.patterns[mask].clone(),
                    (cache.slots[&k] * POINTS) as i32,
                    instance..instance + 1,
                );
            }
            if layer != 1 && !instances.is_empty() {
                if camera {
                    self.stone.bind(&mut pass)
                } else {
                    self.stone_shadow.bind(&mut pass)
                }
                pass.set_vertex_buffer(0, self.stone_vertices.slice(..));
                pass.set_vertex_buffer(1, self.instances.slice(..));
                pass.set_index_buffer(self.stone_indices.slice(..), IndexFormat::Uint32);
                let split = instances.partition_point(|v| v[0][3] >= 0.) as u32;
                pass.draw_indexed(0..self.stone_count, 0, 0..split);
                if split < instances.len() as u32 {
                    pass.draw_indexed(
                        self.stone_count..self.index_count,
                        0,
                        split..instances.len() as u32,
                    );
                }
            }
        }
    }
}

#[test]
fn vertex_cache_handles_reorder_capacity_and_origin() {
    let mut cache = VertexCache::default();
    let tiles: Vec<_> = (0..SLOTS)
        .map(|x| {
            (
                Key {
                    face: 1,
                    level: 12,
                    x: x as u32,
                    y: 0,
                },
                0,
            )
        })
        .collect();
    let origin = mesh_origin(crate::bodies::WGS84, crate::flight::demo(0.).site, 1161.);
    assert_eq!(cache.prepare(1, origin, &tiles).len(), SLOTS);
    let mut next = vec![tiles[10], tiles[0]];
    next[0].1 = 15;
    assert!(cache.prepare(1, origin, &next).is_empty());
    assert_eq!(cache.slots[&next[0].0], 10);
    next[1].0.y = 1;
    assert_eq!(cache.prepare(1, origin, &next).len(), 2);
    assert_eq!(cache.slots.len(), 2);
    assert_eq!(cache.prepare(1, origin + DVec3::X, &next).len(), 2);
    assert_eq!(cache.slots[&next[0].0], 0);
    assert_eq!(cache.prepare(2, origin + DVec3::X, &next).len(), 2);
}

#[test]
fn airborne_origin_limits_uploads_and_near_ground_roundoff() {
    let mut prev = DVec3::ZERO;
    let mut changes = 0;
    for h in 2000..=4000 {
        let site = Site {
            h: h as f64,
            ..crate::bodies::ORIGIN
        };
        let origin = mesh_origin(crate::bodies::WGS84, site, 1161.);
        if prev != origin {
            changes += 1;
        }
        prev = origin;
    }
    assert_eq!(changes, 1);
    for h in [1.7, 1162.7, 4050., 8850.] {
        let site = Site {
            h,
            ..crate::bodies::ORIGIN
        };
        let delta =
            site.ecef(crate::bodies::WGS84) - mesh_origin(crate::bodies::WGS84, site, h - 1.7);
        assert!(delta.abs().max_element() <= 8.);
        assert!(delta.as_vec3().as_dvec3().distance(delta) < 1e-6);
    }
}
