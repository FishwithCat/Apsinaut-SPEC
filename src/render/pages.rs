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
    pub uploaded: usize,
    pub stable: bool,
    pub label: String,
}

pub(super) struct Pages {
    pub table: Buffer,
    pub atlas: Texture,
    provider: Option<Provider>,
    previous: Option<Pose>,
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
    previous: Option<Pose>,
) -> (Vec<usize>, Vec<(usize, Option<usize>)>) {
    let eye = pose.site.ecef(shape);
    let [right, up, forward] = pose.camera();
    let focal = pose.focal();
    // Project eight frames of motion in ECEF, including a turn in place.
    // Discontinuities start a new forecast instead of sweeping across the planet.
    let motion = previous.and_then(|last| {
        let travel = eye - last.site.ecef(shape);
        let turn = forward - last.camera()[2];
        (travel.length() < 0.2 * pose.site.h.max(1000.) && turn.length() < 0.1)
            .then_some((travel * 8., turn * 8.))
    });
    // Reject far-side imagery even when its projection is inside the
    // frustum. Allow the full relief envelope and predicted displacement.
    let horizon = |height: f64| {
        let h = (height + 1000.).max(0.);
        (h * (2. * shape.a.powi(2) / shape.b + h)).sqrt()
    };
    let reach =
        horizon(pose.site.h) + horizon(9000.) + motion.map_or(0., |(travel, _)| travel.length());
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
                    if d > reach {
                        continue;
                    }
                    let texel = side / 256.;
                    let visible = |delta: bevy_math::DVec3| {
                        let z = delta.dot(forward);
                        let range = (delta.length() - radius).max(1.);
                        z >= -radius
                            && range / focal <= texel * if l == 0 { 4. } else { 2.85 }
                            && right.dot(delta).abs() <= z * CENTER.x / focal + radius * 1.5
                            && up.dot(delta).abs() <= z * CENTER.y / focal + radius * 1.5
                    };
                    let ahead = !visible(v);
                    if ahead
                        && !motion.is_some_and(|(travel, turn)| {
                            visible(v - travel - turn * v.dot(forward).max(0.))
                        })
                    {
                        continue;
                    }
                    // Prioritise the centre of the oblique frustum at equal range.
                    let priority = d + 0.25 * (v.length() - v.dot(forward));
                    let id = a * PAGES + offset + y * n + x;
                    if l == 0 {
                        active.push((ahead, priority, a))
                    }
                    parents.insert(id);
                    requests.push(((ahead, l), priority, id, parent));
                    any = true;
                }
            }
            if !any {
                break;
            }
        }
    }
    active.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut active: Vec<_> = active.into_iter().take(ACTIVE).map(|v| v.2).collect();
    // Compose the broadest source first, including where S2 is transparent.
    active.sort_by(|&a, &b| areas[b].metres.total_cmp(&areas[a].metres));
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
            previous: None,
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
            for (a, area) in provider.areas.iter().enumerate().rev() {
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
                            "{} · {:.0} m · {}",
                            if area.orbital { "BMNG 2004" } else { "S2 2021" },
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
            let previous = self
                .previous
                .filter(|_| terrain.generation == self.generation);
            select(&provider.areas, terrain.body.shape, pose, previous)
        };
        self.previous = (!base).then_some(pose);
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
        let mut uploaded = 0;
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
            uploaded += PAGE_BYTES;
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
        // Cap new decode jobs even when the response queue is empty.
        let mut submitted = 0;
        for &(id, parent) in &requests {
            if self.pending.len() >= 12 || submitted >= 4 {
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
            submitted += 1;
        }

        let mut table = [0_u32; 1 + ACTIVE * STRIDE];
        table[0] = active.len() as u32;
        let mut stable = true;
        let mut ready = 0;
        for (i, &a) in active.iter().enumerate() {
            let area = provider.areas[a];
            let start = 1 + i * STRIDE;
            table[start..start + 4].copy_from_slice(
                &[
                    area.west,
                    area.north,
                    area.span,
                    if area.orbital { 1. } else { 0. },
                ]
                .map(|v| (v as f32).to_bits()),
            );
            for (l, &offset) in OFFSETS.iter().enumerate() {
                let n = 1 << l;
                for k in 0..n * n {
                    let id = a * PAGES + offset + k;
                    if !wanted.contains(&id) {
                        continue;
                    }
                    // Decode ahead, but do not expose a child until the
                    // parent has completed its own fade. A reloaded parent
                    // also gates descendants still resident in the atlas.
                    let mut born = 0;
                    if l > 0 {
                        let parent = a * PAGES + OFFSETS[l - 1] + (k / n / 2) * (n / 2) + k % n / 2;
                        if !self.published.contains(&parent) {
                            continue;
                        }
                        born = self.slots[&parent].born + FADE;
                    }
                    if let Some(p) = self.slots.get_mut(&id) {
                        p.born = p.born.max(born);
                        if p.born > self.frame {
                            continue;
                        }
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
            uploaded,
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
        orbital: false,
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
    let pick = |p| select(&[area; 12], shape, p, None).1;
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

#[test]
fn prefetch_leads_motion_but_ignores_teleports() {
    let area = Area {
        orbital: false,
        west: 0.9,
        north: 0.085,
        span: 0.17,
        metres: 10.,
    };
    let mut pose = Pose::new(60000., -90.);
    pose.site.lat = 0.;
    pose.site.lon = 0.;
    let pick = |last| select(&[area], crate::bodies::WGS84, pose, last).1;
    let mut last = pose;
    assert!(pick(None).is_empty());
    last.site.lon = -0.08_f64.to_radians();
    assert!(!pick(Some(last)).is_empty());
    last.site.lon = -1.;
    assert!(pick(Some(last)).is_empty());
}
