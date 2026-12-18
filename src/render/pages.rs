//! Fixed array cache. Publish a child only after its parent is drawable.
//! A visible ancestor cannot be evicted while replacing an unrelated page.
use super::*;
use crate::imagery::*;
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const SLOTS: usize = 96;
const ACTIVE: usize = 8;
const STRIDE: usize = PAGES + 4;
const FADE: u64 = 8;
const OFFSETS: [usize; LEVELS] = [0, 1, 5, 21];

struct Resident {
    slot: usize,
    last: u64,
    born: u64,
    _pin: Option<Arc<()>>,
    source: &'static str,
}

#[derive(Default, Clone, Debug)]
pub struct Status {
    pub wanted: usize,
    pub ready: usize,
    pub failed: usize,
    pub stable: bool,
    pub label: String,
}

pub(super) struct Pages {
    pub table: Buffer,
    pub atlas: Texture,
    provider: Option<Provider>,
    frame: u64,
    generation: u64,
    pending: HashMap<usize, Arc<AtomicBool>>,
    retries: HashMap<usize, (u8, Instant)>,
    slots: HashMap<usize, Resident>,
    pub status: Status,
    hawaii: bool,
    islands: bool,
    base: bool,
    published: HashSet<usize>,
}

fn select(
    areas: &[Area],
    shape: Ellipsoid,
    pose: Pose,
) -> (Vec<usize>, Vec<(usize, Option<usize>)>) {
    let eye = pose.site.ecef(shape);
    let [right, up, forward] = pose.camera();
    let focal = pose.focal();
    let mut active = Vec::new();
    let mut requests = Vec::new();
    for (a, area) in areas.iter().enumerate() {
        let mut parents = HashSet::new();
        for (l, &offset) in OFFSETS.iter().enumerate() {
            let n = 1 << l;
            let side = shape.a * area.span.to_radians() / n as f64;
            let radius = 0.73 * side + 9000.;
            let mut any = false;
            for y in 0..n {
                for x in 0..n {
                    let parent = if l > 0 {
                        let id = a * PAGES + OFFSETS[l - 1] + (y / 2) * (n / 2) + x / 2;
                        if !parents.contains(&id) {
                            continue;
                        }
                        Some(id)
                    } else {
                        None
                    };
                    let v = area.center(l, x, y).ecef(shape) - eye;
                    let d = (v.length() - radius).max(1.);
                    let z = v.dot(forward);
                    // Conservative projection for streaming. Exact slant
                    // footprint and anisotropy are evaluated per fragment.
                    let texel = side / 256.;
                    if d / focal > texel * if l == 0 { 4. } else { 2.5 }
                        || z < -radius
                        || right.dot(v).abs() > z * CENTER.x / focal + radius * 1.5
                        || up.dot(v).abs() > z * CENTER.y / focal + radius * 1.5
                    {
                        continue;
                    }
                    let id = a * PAGES + offset + y * n + x;
                    if l == 0 {
                        active.push((d, a))
                    }
                    parents.insert(id);
                    requests.push((l, d, id, parent));
                    any = true;
                }
            }
            if !any {
                break;
            }
        }
    }
    active.sort_by(|a, b| a.0.total_cmp(&b.0));
    let active: Vec<_> = active.into_iter().take(ACTIVE).map(|v| v.1).collect();
    requests.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let wanted = requests
        .into_iter()
        .filter(|r| active.contains(&(r.2 / PAGES)))
        .take(SLOTS)
        .map(|(_, _, id, p)| (id, p))
        .collect();
    (active, wanted)
}

impl Pages {
    pub fn new(renderer: &Renderer, version: u32, hawaii: bool, islands: bool) -> Self {
        let provider = crate::earth::options().imagery.then_some(()).and_then(|_| {
            match Provider::open(version) {
                Ok(provider) => Some(provider),
                Err(e) => {
                    eprintln!("imagery directory: {e}, using base imagery");
                    None
                }
            }
        });
        let atlas = renderer.device.create_texture(&TextureDescriptor {
            label: Some("orthophoto pages"),
            size: Extent3d {
                width: WIDTHS[0],
                height: WIDTHS[0],
                depth_or_array_layers: if provider.is_some() { SLOTS as u32 } else { 2 },
            },
            mip_level_count: 3,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            view_formats: &[],
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        });
        let table = buffer(
            &renderer.device,
            4 * (1 + ACTIVE * STRIDE) as u64,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
        );
        Self {
            atlas,
            table,
            provider,
            frame: 0,
            generation: 0,
            slots: HashMap::new(),
            pending: HashMap::new(),
            retries: HashMap::new(),
            status: Status::default(),
            hawaii,
            islands,
            base: false,
            published: HashSet::new(),
        }
    }

    fn upload(&self, queue: &Queue, slot: usize, pixels: &[u8]) {
        let mut start = 0;
        for (level, w) in WIDTHS.into_iter().enumerate() {
            let end = start + (w * w * 4) as usize;
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: level as u32,
                    origin: Origin3d {
                        x: 0,
                        y: 0,
                        z: slot as u32,
                    },
                    aspect: TextureAspect::All,
                },
                &pixels[start..end],
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: None,
                },
                Extent3d {
                    width: w,
                    height: w,
                    depth_or_array_layers: 1,
                },
            );
            start = end;
        }
    }

    pub fn image_at(&self, site: Site) -> String {
        if !self.base
            && let Some(provider) = &self.provider
        {
            for (a, area) in provider.areas.iter().enumerate() {
                let [u, v] = area.uv(site);
                if !(0. ..1.).contains(&u) || !(0. ..1.).contains(&v) {
                    continue;
                }
                for (l, offset) in OFFSETS.iter().enumerate().rev() {
                    let n = 1 << l;
                    let id =
                        a * PAGES + offset + (v * n as f64) as usize * n + (u * n as f64) as usize;
                    if self.published.contains(&id) {
                        return format!(
                            "S2 2021 · {:.0} m · {}",
                            area.metres * (8 / n) as f64,
                            self.slots[&id].source
                        );
                    }
                }
            }
        }
        if !self.base
            && self.hawaii
            && (-155.512..-155.).contains(&site.lon.to_degrees())
            && (19.36..19.872).contains(&site.lat.to_degrees())
        {
            "S2 2021 · 10 m"
        } else if self.islands
            && (-158. ..-152.).contains(&site.lon.to_degrees())
            && (17. ..22.).contains(&site.lat.to_degrees())
        {
            "BMNG · 460 m"
        } else {
            "BMNG · 15 km"
        }
        .into()
    }

    pub fn update(&mut self, queue: &Queue, pose: Pose, terrain: &Ground, base: bool) {
        self.base = base;
        self.published.clear();
        let label = self.image_at(pose.site);
        let Some(provider) = &self.provider else {
            self.status = Status {
                label,
                stable: true,
                ..Default::default()
            };
            return;
        };
        self.frame += 1;
        let (active, requests) = if base {
            Default::default()
        } else {
            select(&provider.areas, terrain.body.shape, pose)
        };
        let wanted: HashSet<_> = requests.iter().map(|p| p.0).collect();
        self.pending.retain(|id, cancel| {
            if terrain.generation == self.generation && wanted.contains(id) {
                return true;
            }
            cancel.store(true, Ordering::Release);
            false
        });
        self.retries
            .retain(|id, _| terrain.generation == self.generation && wanted.contains(id));
        self.generation = terrain.generation;
        for id in &wanted {
            if let Some(page) = self.slots.get_mut(id) {
                page.last = self.frame
            }
        }
        let budget = (2usize << 20).saturating_sub(terrain.admitted_bytes);
        for _ in 0..budget / PAGE_BYTES {
            let Ok((job, result)) = provider.replies.try_recv() else {
                break;
            };
            let id = job.id;
            if job.generation != self.generation || job.cancel.load(Ordering::Acquire) {
                continue;
            }
            self.pending.remove(&id);
            let page = match result {
                Ok(page) => page,
                Err(e) => {
                    let (n, until) = self.retries.entry(id).or_insert((0, Instant::now()));
                    if matches!(e.kind(), std::io::ErrorKind::NotFound) {
                        *n = 3;
                    } else {
                        *n += 1;
                    }
                    *until = Instant::now() + Duration::from_millis(100 << *n);
                    if crate::stream::diagnostics() {
                        eprintln!("imagery {id}: {e}")
                    }
                    continue;
                }
            };
            self.retries.remove(&id);
            let slot = if self.slots.len() < SLOTS {
                self.slots.len()
            } else {
                let victim = *self
                    .slots
                    .iter()
                    .filter(|(_, p)| p.last != self.frame)
                    .min_by_key(|(_, p)| p.last)
                    .unwrap()
                    .0;
                self.slots.remove(&victim).unwrap().slot
            };
            self.upload(queue, slot, &page.pixels);
            self.slots.insert(
                id,
                Resident {
                    slot,
                    last: self.frame,
                    born: self.frame,
                    _pin: page.pin,
                    source: page.source,
                },
            );
        }
        for &(id, parent) in &requests {
            if self.pending.len() >= 12 {
                break;
            }
            if self.slots.contains_key(&id)
                || self.pending.contains_key(&id)
                || parent.is_some_and(|p| !self.slots.contains_key(&p))
                || self
                    .retries
                    .get(&id)
                    .is_some_and(|&(n, t)| n >= 3 || Instant::now() < t)
            {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            if provider
                .jobs
                .try_send(Job {
                    id,
                    generation: self.generation,
                    cancel: cancel.clone(),
                })
                .is_err()
            {
                break;
            }
            self.pending.insert(id, cancel);
        }

        let mut table = [0_u32; 1 + ACTIVE * STRIDE];
        table[0] = active.len() as u32;
        let mut stable = true;
        let mut ready = 0;
        for (i, &a) in active.iter().enumerate() {
            let area = provider.areas[a];
            let start = 1 + i * STRIDE;
            table[start..start + 4].copy_from_slice(
                &[area.west, area.north, area.span, area.metres].map(|v| (v as f32).to_bits()),
            );
            for (l, &offset) in OFFSETS.iter().enumerate() {
                let n = 1 << l;
                for k in 0..n * n {
                    let id = a * PAGES + offset + k;
                    if !wanted.contains(&id) {
                        continue;
                    }
                    if let Some(p) = self.slots.get(&id) {
                        let age = (self.frame - p.born + 1).min(FADE);
                        stable &= age == FADE;
                        ready += 1;
                        table[start + 4 + offset + k] = p.slot as u32 + 1 + ((age as u32) << 16);
                        self.published.insert(id);
                    }
                }
            }
        }
        let failed = self.retries.values().filter(|&&(n, _)| n >= 3).count();
        let label = self.image_at(pose.site);
        self.status = Status {
            wanted: wanted.len(),
            ready,
            failed,
            stable: stable && ready == wanted.len(),
            label,
        };
        queue.write_buffer(
            &self.table,
            0,
            bytemuck::cast_slice(&table[..1 + active.len() * STRIDE]),
        );
    }
}
impl Drop for Pages {
    fn drop(&mut self) {
        for cancel in self.pending.values() {
            cancel.store(true, Ordering::Release)
        }
    }
}

#[test]
fn footprint_drives_requests_across_date_line_and_keeps_ancestors() {
    let area = Area {
        west: 179.92,
        north: 0.08,
        span: 0.16,
        metres: 10.,
    };
    let mut pose = Pose {
        site: Site {
            lon: (-179.99_f64).to_radians(),
            lat: 0.,
            h: 12000.,
        },
        pitch: -std::f64::consts::FRAC_PI_2,
        yaw: 0.,
        sun: bevy_math::DVec3::X,
        photo: Photo::default(),
    };
    let shape = Ellipsoid {
        a: 6378000.,
        b: 6357000.,
    };
    assert!(area.uv(pose.site).iter().all(|v| (0. ..1.).contains(v)));
    let pick = |p| select(&[area; 12], shape, p).1;
    let low = pick(pose);
    assert_eq!(low.len(), SLOTS);
    let mut seen = HashSet::new();
    for (id, parent) in low {
        assert!(parent.is_none_or(|key| seen.contains(&key)));
        assert!(seen.insert(id));
    }
    pose.site.h = 200000.;
    assert!(pick(pose).len() < SLOTS);
    pose.site.h = 36e6;
    assert!(pick(pose).is_empty());
}
