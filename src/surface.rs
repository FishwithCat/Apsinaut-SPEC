//! A cut through six quadtrees. A cached group contains all four children,
// so replacing a parent is atomic even if the disk read fails halfway through.
use crate::water::Cover;
use crate::{geo::*, planet::*, stream::*, tiles::*};
use bevy_math::DVec3;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::{
    collections::BinaryHeap,
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Lod {
    Adaptive,
    #[default]
    Hysteresis,
    Morph,
}

pub const SPLITS: usize = 320;
const CAPACITY: usize = 768;
// Four vertices of 16 bytes per sample in a sibling group.
const UPLOAD_GROUPS: usize = (2 << 20) / (4 * POINTS * 16);
const ROOTS: [u8; 6] = [0, 1, 2, 3, 4, 5];

static NEXT_VIEW: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    Loading,
    NoCoverage,
    Failed,
    Corrupt,
}
#[derive(Clone, Copy, Debug)]
pub struct SurfaceQuery {
    pub key: Key,
    pub stitch: usize,
    pub height: f64,
    pub normal: DVec3,
    pub cover: Cover,
    pub error: f64,
    pub layer: ElevationLayer,
    pub level: u8,
    pub status: Readiness,
}

// Conservative tangent to a shell beneath all terrain. Heights can be
// negative on a body without a sea. Use the largest radius of curvature.
fn horizon(body: BodyDefinition, h: f64) -> f64 {
    let r = body.shape.a.powi(2) / body.shape.b;
    let height = (h - body.min_height).max(0.);
    (height * (2. * r + height)).sqrt()
}

#[derive(Clone, Copy)]
struct Bounds {
    center: DVec3,
    radius: f64,
    error: f64,
    horizon: f64,
    branch: bool,
}

struct View {
    eye: DVec3,
    axes: [DVec3; 3],
    horizon: f64,
    up: DVec3,
    pin: bool,
    wide_shadows: bool,
    target: Option<DVec3>,
    target_level: u8,
    ahead: Option<DVec3>,
    slopes: [f64; 2],
    margins: [f64; 2],
    focal: f64,
}

impl View {
    fn new(body: BodyDefinition, p: Pose) -> Self {
        let tan = (p.photo.hfov.to_radians() * 0.5).tan();
        let slopes = [tan, tan * HEIGHT as f64 / WIDTH as f64].map(|s| (s * 1000.).ceil() / 1000.);
        Self {
            slopes,
            margins: slopes.map(|s| (s.hypot(1.) * 1000.).ceil() / 1000.),
            focal: 0.5 * WIDTH as f64 / tan,
            eye: p.site.ecef(body.shape),
            axes: p.camera(),
            up: p.site.enu()[2],
            horizon: horizon(body, p.site.h),
            target: None,
            target_level: ((body.shape.a * 32. / p.site.h.max(1.)).log2().ceil() as u8).max(3),
            ahead: None,
            wide_shadows: false,
            pin: p.site.h < 11_000.,
        }
    }
    fn visible(&self, b: &Bounds) -> bool {
        let v = b.center - self.eye;
        let r = b.radius;
        if v.length() > self.horizon + b.horizon + r + 200. {
            return false;
        }
        let [right, up, forward] = self.axes;
        let z = forward.dot(v);
        z >= -r
            && right.dot(v).abs() <= self.slopes[0] * z + self.margins[0] * r
            && up.dot(v).abs() <= self.slopes[1] * z + self.margins[1] * r
    }
    fn priority(&self, key: Key, b: &Bounds, retain: bool) -> u32 {
        if !b.branch {
            return 0;
        }
        if self.pin {
            let foot = Key::at(self.up, key.level);
            if foot == key {
                return u32::MAX;
            }
            // Pin neighbours behind the camera too. At the finest level
            // keep an extra ring for the 15 m stone field and its shadows.
            let ring = if key.level == 19 { 2 } else { 1 };
            if key.face == foot.face
                && key.x.abs_diff(foot.x) <= ring
                && key.y.abs_diff(foot.y) <= ring
            {
                return u32::MAX - 1;
            }
        }
        if key.level < self.target_level
            && self.target.is_some_and(|up| Key::at(up, key.level) == key)
        {
            return u32::MAX - 2;
        }
        let prefetch = || u32::from(self.ahead.is_some_and(|up| Key::at(up, key.level) == key));
        if !self.visible(b) {
            return prefetch();
        }
        // Project the measured residual and chord sagitta at the near bound.
        let d = (self.eye.distance(b.center) - b.radius).max(1.);
        // Keep the 1.5 px split threshold. Retain the preceding cut
        // down to 1.2 px, including ties when the split budget is full.
        let pixels = self.focal * b.error / d * if retain { 1.25 } else { 1. };
        if pixels < 1.5 {
            prefetch()
        } else {
            (pixels as f32).to_bits()
        }
    }
}

struct Failure {
    status: Readiness,
    attempts: u8,
    retry: Instant,
    last: u64,
}
struct Resident {
    children: Group,
    last: u64,
}

pub struct Surface {
    pub body: BodyDefinition,
    pub generation: u64,
    source: Arc<dyn TileSource>,
    pipeline: Pipeline,
    roots: [Tile; 6],
    bounds: HashMap<Key, Bounds>,
    cache: HashMap<Key, Resident>,
    failed: HashMap<Key, Failure>,
    wanted: Vec<Key>,
    previous: Option<DVec3>,
    pub target: Option<Site>,
    transition: HashMap<Key, Tile>,

    correction: f64,
    settling: bool,
    splits: HashSet<Key>,
    previous_splits: HashSet<Key>,
    pub review_level: Option<u8>,
    pub patterns: [Vec<u32>; 16],
    pub visible: Vec<(Key, usize)>,
    pub casters: Vec<(Key, usize)>,
    pub admitted_bytes: usize,
    pub ground: f64,
    pub level: u8,
    frame: u64,
    lod: Lod,
}

impl Surface {
    pub fn new(body: BodyDefinition, path: Option<&Path>) -> Self {
        let source = body.source(path);
        let roots = ROOTS.map(|i| source.read(Key::root(i)).expect("validated root"));
        let pipeline = Pipeline::new(source.clone());
        let mut surface = Self {
            body,
            source,
            pipeline,
            generation: NEXT_VIEW.fetch_add(1, Ordering::Relaxed),
            roots,
            bounds: HashMap::default(),
            cache: HashMap::default(),
            wanted: Vec::new(),
            previous: None,
            target: None,
            settling: false,
            transition: HashMap::default(),

            correction: 0.,
            failed: HashMap::default(),
            splits: HashSet::default(),
            previous_splits: HashSet::default(),
            review_level: None,
            patterns: std::array::from_fn(indices),
            visible: Vec::new(),
            casters: Vec::new(),
            admitted_bytes: 0,
            ground: 0.,
            level: 0,
            frame: 0,
            lod: crate::earth::options().lod,
        };
        for k in ROOTS.map(Key::root) {
            surface.describe(k, surface.source.summary(k).expect("root summary"))
        }
        surface
    }

    fn describe(&mut self, k: Key, e: Summary) {
        let shape = self.body.shape;
        let center = position(shape, k.direction(N / 2, N / 2), (e.low + e.high) * 0.5);
        let scale = 1. / (1u32 << k.level) as f64;
        let r = shape.a * shape.a / shape.b;
        // A rectangular cube patch lies inside the circular cone through
        // its furthest corner. Bound tangential motion by the maximum
        // curvature radius times its angle. The component along the
        // central normal grows no faster than R * integral(sin(angle)).
        let half_height = (e.high - e.low) * 0.5;
        let outer = r + e.high.max(0.);
        let radius = if k.level >= 8 {
            let up = k.direction(N / 2, N / 2).normalize();
            let chord_sq = [(0, 0), (0, N), (N, 0), (N, N)]
                .into_iter()
                .map(|(i, j)| up.distance_squared(k.direction(i, j).normalize()))
                .fold(0., f64::max);
            let angle = 2. * (0.5 * chord_sq.sqrt()).asin();
            (outer * angle).hypot(half_height + outer * chord_sq * 0.5)
        } else {
            outer * std::f64::consts::SQRT_2 * scale + half_height
        };
        let sag = r * (scale / N as f64).powi(2);
        self.bounds.insert(
            k,
            Bounds {
                center,
                radius,
                error: e.error + sag,
                horizon: horizon(self.body, e.high),
                branch: e.branch,
            },
        );
    }

    fn accept(&mut self, (request, reply): Reply) {
        let key = request.key;
        if request.generation != self.generation
            || request.layer != self.body.layer
            || !self
                .pipeline
                .pending
                .get(&key)
                .is_some_and(|t| t.request == request)
        {
            return;
        }
        self.pipeline.pending.remove(&key);
        match reply {
            Ok(children) => {
                self.admitted_bytes += 4 * POINTS * 16;
                self.failed.remove(&key);
                for (child, e) in key.children().into_iter().zip(children.summaries) {
                    self.describe(child, e)
                }
                self.cache.insert(
                    key,
                    Resident {
                        children,
                        last: self.frame,
                    },
                );
            }
            Err(e) => {
                let status = match e.kind() {
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => Readiness::Corrupt,
                    io::ErrorKind::NotFound => Readiness::NoCoverage,
                    _ => Readiness::Failed,
                };
                let attempts = self.failed.get(&key).map_or(1, |f| f.attempts + 1);
                if diagnostics() {
                    eprintln!("terrain {key:?}: {e}, keeping parent")
                }
                self.failed.insert(
                    key,
                    Failure {
                        status,
                        attempts,
                        retry: Instant::now() + Duration::from_millis(40 << attempts),
                        last: self.frame,
                    },
                );
            }
        }
    }

    pub fn region(&self) -> Option<Region> {
        self.source.region()
    }

    pub fn tile(&self, key: Key) -> &Tile {
        if let Some(tile) = self.transition.get(&key) {
            return tile;
        }
        if key.level == 0 {
            &self.roots[key.face as usize]
        } else {
            &self.cache[&key.parent()].children.tiles[((key.y % 2) * 2 + key.x % 2) as usize]
        }
    }

    // Splitting k requires all adjacent tiles at least as fine as k.
    // Prerequisites recurse only towards the roots. No partial replacement.
    fn split(&mut self, k: Key) -> bool {
        if self.splits.contains(&k) {
            return true;
        }
        if self.review_level.is_some_and(|limit| k.level >= limit)
            || self.splits.len() >= SPLITS
            || !self.bounds.get(&k).is_some_and(|b| b.branch)
        {
            return false;
        }
        if k.level > 0 {
            if !self.split(k.parent()) {
                return false;
            }
            let mut balanced = true;
            for n in k.neighbors() {
                if n.parent() != k.parent() {
                    balanced &= self.split(n.parent());
                }
            }
            if !balanced || self.splits.len() >= SPLITS {
                return false;
            }
        }
        if let Some(group) = self.cache.get_mut(&k) {
            group.last = self.frame;
            self.splits.insert(k);
            return true;
        }
        if let Some(f) = self.failed.get_mut(&k) {
            f.last = self.frame;
            if f.status != Readiness::Failed || f.attempts >= 3 || Instant::now() < f.retry {
                return false;
            }
        }
        if self.wanted.len() < IN_FLIGHT && !self.wanted.contains(&k) {
            self.wanted.push(k)
        }
        false
    }

    pub fn changing(&self) -> impl Iterator<Item = Key> + '_ {
        self.transition.keys().copied()
    }

    fn draw_bounds(&self, k: Key) -> Bounds {
        let mut bounds = self.bounds[&k];
        if self.transition.contains_key(&k) {
            bounds.radius += self.correction.abs();
        }
        bounds
    }

    // The 16 m contact map has an 8*sqrt(2) m half-diagonal. Allow
    // extra room for texel snapping and the depth clip at +/-64 m.
    pub fn casts_contact(&self, k: Key, eye: DVec3, sun: DVec3) -> bool {
        let b = self.draw_bounds(k);
        let delta = b.center - eye;
        delta.dot(sun).abs() <= 64.1 + b.radius
            && delta.cross(sun).length_squared() <= (11.4 + b.radius).powi(2)
    }

    pub fn casts_far(&self, k: Key, (anchor, mountain): (DVec3, bool), sun: DVec3) -> bool {
        let b = self.draw_bounds(k);
        let delta = b.center - anchor;
        if mountain {
            return delta.dot(sun).abs() <= crate::terrain::MOUNTAIN_DEPTH * 0.5 + 1. + b.radius
                && delta.cross(sun).length_squared()
                    <= (crate::terrain::MOUNTAIN_SPAN * std::f64::consts::SQRT_2 + 1. + b.radius)
                        .powi(2);
        }
        // Circumscribe the 4400 m square and allow a metre for GPU roundoff.
        delta.dot(sun).abs() <= 4097. + b.radius
            && delta.cross(sun).length_squared() <= (3113. + b.radius).powi(2)
    }

    fn mask(&self, k: Key) -> usize {
        if k.level == 0 {
            return 0;
        }
        let mut mask = 0;
        for (i, n) in k.neighbors().into_iter().enumerate() {
            if n.parent() != k.parent() && !self.splits.contains(&n.parent()) {
                mask |= 1 << i;
            }
        }
        mask
    }

    fn visit(&mut self, k: Key, view: &View) {
        if self.splits.contains(&k) {
            for c in k.children() {
                self.visit(c, view)
            }
        } else if view.visible(&self.draw_bounds(k)) {
            self.visible.push((k, self.mask(k)));
        } else if k.level >= (if view.wide_shadows { 8 } else { 11 })
            && view.eye.distance(self.bounds[&k].center)
                < (if view.wide_shadows { 76000. } else { 5200. }) + self.draw_bounds(k).radius
        {
            self.casters.push((k, self.mask(k)));
        }
    }

    /// Test the actual visible cut, including peaks beyond the ellipsoid
    /// limb and signed terrain below it. A vacuum has no implicit sea.
    pub fn pick(&self, pose: Pose, pixel: bevy_math::DVec2) -> Option<Site> {
        let shape = self.body.shape;
        let eye = pose.site.ecef(shape);
        let ray = pose.ray(pixel);
        let reference = shape.intersect(eye, ray);
        if self.body.analytic() {
            return reference.map(|t| shape.site(eye + ray * t));
        }
        let mut nearest = match self.body.environment.water_m {
            Some(0.) => reference.filter(|_| pose.site.h >= 0.),
            Some(h) => Ellipsoid {
                a: shape.a + h,
                b: shape.b + h,
            }
            .intersect(eye, ray),
            None => None,
        }
        .filter(|&t| {
            self.body
                .hydrography()
                .is_none_or(|mask| mask.at(shape.site(eye + ray * t)) == Cover::Ocean)
        })
        .unwrap_or(f64::INFINITY);
        for &(key, mask) in &self.visible {
            let bounds = self.draw_bounds(key);
            let v = bounds.center - eye;
            let t = v.dot(ray).clamp(0., nearest);
            if (v - ray * t).length_squared() <= bounds.radius.powi(2) {
                self.tile(key)
                    .trace(eye, ray, &self.patterns[mask], &mut nearest);
            }
        }
        if !nearest.is_finite() && self.body.hydrography().is_some() && pose.site.h >= 0. {
            return reference.map(|t| shape.site(eye + ray * t));
        }
        nearest.is_finite().then(|| shape.site(eye + ray * nearest))
    }

    // A small sorted cut signature for the visual scatter cache. Include
    // behind-camera surfaces and the final frame of a contact transition.
    pub fn nearby(&self, center: DVec3, radius: f64) -> Vec<(Key, usize)> {
        let mut keys = vec![];
        let mut todo = Vec::from(ROOTS.map(Key::root));
        while let Some(k) = todo.pop() {
            let b = self.draw_bounds(k);
            if b.center.distance_squared(center) > (b.radius + radius).powi(2) {
                continue;
            }
            if self.splits.contains(&k) {
                todo.extend(k.children())
            } else {
                keys.push((k, self.mask(k)))
            }
        }
        keys
    }

    pub fn query(&self, p: Site) -> Option<SurfaceQuery> {
        let up = p.enu()[2];
        let mut key = Key::at(up, 0);
        while self.splits.contains(&key) {
            key = Key::at(up, key.level + 1)
        }
        let sample = |k: Key| {
            let (height, normal) = if self.body.analytic() {
                (0., up)
            } else {
                // Start with the predicted 2x2 fan. Chords and blended
                // vertices can move a boundary, so retain the full fallback.
                let axis = (k.face / 2) as usize;
                let index = |i: usize, origin: u32| {
                    let t = (1. + up[i] / up[axis].abs()) * (0.5 * (1u32 << k.level) as f64);
                    (((t - origin as f64) * N as f64) as usize).min(N - 1) | 1
                };
                let center =
                    (index((axis + 2) % 3, k.y) * SIDE + index((axis + 1) % 3, k.x)) as u32;
                let pattern = &self.patterns[self.mask(k)];
                let tris = pattern.as_chunks::<3>().0;
                let begin = tris.partition_point(|tri| tri[0] < center) * 3;
                let tile = self.tile(k);
                tile.ground(
                    self.body.shape,
                    p,
                    &pattern[begin..(begin + 24).min(pattern.len())],
                )
                .or_else(|| tile.ground(self.body.shape, p, pattern))?
            };
            let cover = self
                .body
                .hydrography()
                .map_or(Cover::Land, |mask| mask.at(p));
            let ocean =
                cover == Cover::Ocean && self.body.environment.water_m.is_some_and(|h| height <= h);
            // The mask controls material independently of a coarse coastal
            // triangle projecting above the reference ocean. Keep the closest
            // surface for contact, as in the depth composite.
            let status = if self.pipeline.pending.contains_key(&k) {
                Readiness::Loading
            } else {
                self.failed.get(&k).map_or(Readiness::Ready, |f| f.status)
            };
            Some(SurfaceQuery {
                key: k,
                stitch: self.mask(k),
                height: if ocean {
                    self.body.environment.water_m.unwrap()
                } else {
                    height
                },
                normal: if matches!(cover, Cover::Ocean | Cover::Inland) {
                    up
                } else {
                    normal
                },
                cover,
                error: if self.body.analytic() {
                    0.
                } else {
                    self.bounds[&k].error
                },
                layer: self.body.layer,
                level: k.level,
                status,
            })
        };
        if let Some(h) = sample(key) {
            return Some(h);
        }
        // A straight ECEF edge can project slightly across its parametric
        // boundary. Follow the adjacent cut in that case.
        for mut other in key.neighbors() {
            if other.level > 0 && !self.splits.contains(&other.parent()) {
                other = other.parent()
            }
            if self.splits.contains(&other) {
                for c in other.children() {
                    if let Some(h) = sample(c) {
                        return Some(h);
                    }
                }
            } else if let Some(h) = sample(other) {
                return Some(h);
            }
        }
        None
    }

    pub fn update(&mut self, pose: Pose) {
        self.select_cut(pose);
        self.reproject(pose);
    }

    // Ground following needs a cut before resolving camera height. Cull
    // only once, after placement, so the same cut drives every pass.
    pub fn select_cut(&mut self, pose: Pose) {
        self.frame += 1;
        self.admitted_bytes = 0;
        // Bound newly admitted terrain. Reprojecting existing geometry
        // after an origin change is separate from streaming admission.
        for _ in 0..UPLOAD_GROUPS {
            let Ok(reply) = self.pipeline.replies.try_recv() else {
                break;
            };
            self.accept(reply)
        }
        let mut view = View::new(self.body, pose);
        view.target = self.target.map(|t| t.enu()[2]);
        if !self.settling
            && let Some(up) = self.previous
        {
            let delta = view.up - up;
            if (1e-16..0.01).contains(&delta.length_squared()) {
                view.ahead = Some((view.up + delta * 12.).normalize());
            }
        }
        let old = (!self.settling
            && view.pin
            && self.previous.is_some_and(|v| v.dot(view.up) > 0.999999))
        .then(|| self.query(pose.site))
        .flatten();
        self.previous = Some(view.up);
        self.wanted.clear();
        std::mem::swap(&mut self.splits, &mut self.previous_splits);
        self.splits.clear();
        // Force the target branch for offline comparisons, retaining the
        // ordinary balanced split and parent fallback everywhere else.
        if let (Some(level), Some(target)) = (self.review_level, self.target) {
            for l in 0..level {
                if !self.split(Key::at(target.enu()[2], l)) {
                    break;
                }
            }
        }
        let score = |s: &Self, k| {
            let retain = !s.settling && s.lod != Lod::Adaptive && s.previous_splits.contains(&k);
            view.priority(k, &s.bounds[&k], retain)
        };
        let mut heap = BinaryHeap::new();
        for k in ROOTS.map(Key::root) {
            heap.push((score(self, k), k));
        }
        let mut drawn = None;
        while let Some((priority, k)) = heap.pop() {
            if priority == 0 || self.splits.len() >= SPLITS {
                break;
            }
            // A forecast may request descendants but must never promote
            // them on screen. All normal priorities sort above prefetch.
            if priority == 1 && drawn.is_none() {
                drawn = Some(self.splits.clone());
            }
            if self.split(k) {
                for c in k.children() {
                    let score = score(self, c);
                    if score > 0 {
                        heap.push((score, c))
                    }
                }
            }
        }
        if let Some(cut) = drawn {
            self.splits = cut;
        }
        self.pipeline
            .schedule(self.body.layer, self.generation, &self.wanted);
        // A failure is quarantined for this visit. Re-entry after the
        // group leaves the requested cut starts a fresh retry budget.
        self.failed
            .retain(|k, f| f.last == self.frame || self.pipeline.pending.contains_key(k));
        if self.cache.len() > CAPACITY {
            let mut ages: Vec<_> = self.cache.values().map(|g| g.last).collect();
            let excess = ages.len() - CAPACITY;
            let cutoff = *ages.select_nth_unstable(excess).1;
            self.cache
                .retain(|_, g| g.last > cutoff || g.last == self.frame);
        }
        if self.bounds.len() > CAPACITY * 8 {
            self.bounds
                .retain(|k, _| k.level == 0 || self.cache.contains_key(&k.parent()));
        }
        self.transition.clear();
        if self.lod == Lod::Morph && self.review_level.is_none() {
            self.morph(&view)
        }
        self.blend(pose.site, old);
        if let Some(sample) = self.query(pose.site) {
            self.ground = sample.height;
            self.level = sample.level;
        }
    }

    pub fn wide_shadows(&self, site: Site) -> bool {
        self.region().is_some_and(|r| r.margin(site) > -0.3) && site.h - self.ground < 24000.
    }
    pub fn reproject(&mut self, pose: Pose) {
        let mut view = View::new(self.body, pose);
        view.wide_shadows = self.wide_shadows(pose.site);
        self.visible.clear();
        self.casters.clear();
        for root in ROOTS.map(Key::root) {
            self.visit(root, &view)
        }
    }

    // Experimental comparison. Only move new interior samples toward
    // their parent triangle. Every edge and inherited vertex stays fixed.
    fn morph(&mut self, view: &View) {
        for &key in &self.splits {
            let b = &self.bounds[&key];
            let d = (view.eye.distance(b.center) - b.radius).max(1.);
            let weight = ((view.focal * b.error / d - 1.2) / 0.6).clamp(0., 1.);
            if weight >= 1. || !view.visible(b) || (view.pin && Key::at(view.up, key.level) == key)
            {
                continue;
            }
            for k in key.children() {
                if self.splits.contains(&k) {
                    continue;
                }
                let mut tile = self.tile(k).clone();
                for j in 1..N {
                    for i in 1..N {
                        let stride = match (i % 2, j % 2) {
                            (0, 0) => continue,
                            (1, 0) => 1,
                            (0, 1) => SIDE,
                            _ if (i / 2 + j / 2) % 2 == 0 => SIDE + 1,
                            _ => SIDE - 1,
                        };
                        let a = j * SIDE + i;
                        let parent = (tile.points[a - stride] + tile.points[a + stride]) * 0.5;
                        tile.points[a] = parent.lerp(tile.points[a], weight);
                    }
                }
                self.transition.insert(k, tile);
            }
        }
    }

    // Carry a vertical correction over the contact patch while a finer
    // mesh arrives. Use the same ECEF function on both copies of every
    // boundary vertex. Queries, picking and Metal share these exact vertices.
    fn blend(&mut self, site: Site, old: Option<SurfaceQuery>) {
        let Some(old) = old else {
            self.correction = 0.;
            return;
        };
        let Some(next) = self.query(site) else {
            self.correction = 0.;
            return;
        };
        if next.level != old.level {
            self.correction = old.height - next.height;
        }
        self.correction *= 0.72;
        if self.correction.abs() < 0.001 {
            self.correction = 0.;
            return;
        }
        let up = site.enu()[2];
        let anchor = Site {
            h: next.height,
            ..site
        }
        .ecef(self.body.shape);
        let cell = 2. * self.body.shape.a / (N << next.level) as f64;
        let radius = (cell * 3.).max(self.correction.abs() * 2.).max(4.);
        let delta = |p: DVec3| {
            let w = (2. - p.distance(anchor) / radius).clamp(0., 1.);
            up * (self.correction * w * w * (3. - 2. * w))
        };
        let mut todo = Vec::from(ROOTS.map(Key::root));
        while let Some(k) = todo.pop() {
            let b = &self.bounds[&k];
            if b.center.distance(anchor) > b.radius + 2. * radius {
                continue;
            }
            if self.splits.contains(&k) {
                todo.extend(k.children());
                continue;
            }
            let original = self.tile(k);
            if !original
                .points
                .iter()
                .any(|p| p.distance_squared(anchor) < 4. * radius * radius)
            {
                continue;
            }
            let mut tile = original.clone();
            for p in &mut tile.points {
                *p += delta(*p)
            }
            self.transition.insert(k, tile);
        }
    }

    // Only deterministic captures and bounded local placement may wait.
    pub fn settle(&mut self, pose: Pose) {
        self.settle_for(pose, Duration::from_secs(10))
    }

    pub fn settle_for(&mut self, pose: Pose, budget: Duration) {
        let deadline = Instant::now() + budget;
        self.settling = true;
        loop {
            self.update(pose);
            if self.pipeline.pending.is_empty() {
                if let Some(until) = self
                    .failed
                    .values()
                    .filter(|f| f.status == Readiness::Failed && f.attempts < 3)
                    .map(|f| f.retry)
                    .min()
                {
                    std::thread::sleep(
                        until
                            .min(deadline)
                            .saturating_duration_since(Instant::now()),
                    );
                } else if self.wanted.is_empty() {
                    break;
                }
            } else {
                while !self.pipeline.pending.is_empty() {
                    let Ok(reply) = self
                        .pipeline
                        .replies
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    else {
                        break;
                    };
                    self.accept(reply);
                }
            }
            if Instant::now() >= deadline {
                eprintln!("terrain settle deadline reached, keeping available cut");
                break;
            }
        }
        self.settling = false;
        self.admitted_bytes = 0;
    }

    pub fn requested_level(&self, p: Pose, q: &SurfaceQuery) -> u8 {
        if let Some(level) = self.review_level {
            return level;
        }
        let mut view = View::new(self.body, p);
        view.target = self.target.map(|s| s.enu()[2]);
        q.level + u8::from(view.priority(q.key, &self.bounds[&q.key], false) > 0)
    }

    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    pub fn failures(&self) -> usize {
        self.failed.len()
    }

    pub fn pending(&self) -> usize {
        self.pipeline.pending.len()
    }
}

// Pair every emitted boundary segment by exact ECEF endpoints. This
// checks the entire closed shell, including the hidden side and corners.
pub fn closed(s: &Surface) {
    let mut leaves: Vec<_> = ROOTS.map(Key::root).into();
    let mut edges = HashMap::default();
    while let Some(k) = leaves.pop() {
        if s.splits.contains(&k) {
            leaves.extend(k.children());
            continue;
        }
        let mask = s.mask(k);
        for (i, n) in k.neighbors().into_iter().enumerate() {
            assert!(n.neighbors().contains(&k));
            if k.level > 1 && mask & (1 << i) != 0 {
                assert!(s.splits.contains(&n.parent().parent()));
            }
        }
        let tile = s.tile(k);
        for &[_, a, b] in s.patterns[mask].as_chunks::<3>().0 {
            let (i, j) = (a as usize, b as usize);
            if (i % SIDE == j % SIDE && (i % SIDE == 0 || i % SIDE == N))
                || (i / SIDE == j / SIDE && (i / SIDE == 0 || i / SIDE == N))
            {
                let mut edge = [i, j].map(|v| tile.points[v].to_array().map(f64::to_bits));
                edge.sort();
                *edges.entry(edge).or_insert(0) += 1;
            }
        }
    }
    assert!(
        edges.values().all(|&v| v == 2),
        "unpaired edges: {}",
        edges.values().filter(|&&v| v != 2).count()
    );
    assert!(s.cache.len() <= CAPACITY && s.pending() <= IN_FLIGHT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bodies::*;
    #[cfg(feature = "earth-data")]
    use crate::flight::demo;

    #[cfg(feature = "earth-data")]
    #[test]
    fn partial_and_settled_cuts_are_closed() {
        let mut s = Surface::new(EARTH, Some(&detail_path()));
        let mut p = demo(0.);
        s.update(p);
        assert!(s.pending() > 0);
        closed(&s);
        s.settle(p);
        assert_eq!(s.level, 20);
        assert!((s.ground - 1161.).abs() < 1.);
        closed(&s);
        let h = s.ground;
        p.yaw += std::f64::consts::PI;
        s.settle(p);
        assert_eq!(h, s.ground);
        p.site = Site {
            lat: ORIGIN.lat + 300. / R,
            lon: ORIGIN.lon + 650. / (R * ORIGIN.lat.cos()),
            h: 1000.,
        };
        s.settle(p);
        assert!(h - s.ground > 350.);
        p.pitch = -1.4;
        for (lat, lon, h) in [
            (19.82_f64, -155.47_f64, 4800.),
            (66., 180., 6000.),
            (90., 120., 200000.),
            (-90., 0., 3000.),
            (35.26438968, 135., 80000.),
            (28., 45., 800000.),
        ] {
            p.site = Site {
                lat: lat.to_radians(),
                lon: lon.to_radians(),
                h,
            };
            s.update(p);
            closed(&s);
            s.settle(p);
            closed(&s);
            match lat {
                19.82 => {
                    assert_eq!(s.level, 13);
                    assert!((4100.0..4250.).contains(&s.ground))
                }
                66. => {
                    assert!(s.ground > 100.);
                    p.site.lon *= -1.;
                    assert!((s.query(p.site).unwrap().height - s.ground).abs() < 1e-6);
                }
                -90. => assert!((2700.0..2900.).contains(&s.ground)),
                _ => (),
            }
        }
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn mountain_transitions_keep_picking_on_a_closed_cut() {
        use crate::diagnostics::mountain;
        for lod in [Lod::Adaptive, Lod::Hysteresis, Lod::Morph] {
            let mut s = Surface::new(EARTH, Some(&detail_path()));
            s.lod = lod;
            s.settle(mountain(0.));
            let mut changing = false;
            for i in 0..=40 {
                let p = mountain(f64::from(i) * 0.5);
                s.update(p);
                closed(&s);
                assert!(s.ground < p.site.h);
                assert!(s.admitted_bytes <= 2 << 20);
                let hit = s.pick(p, CENTER).unwrap();
                assert!((s.query(hit).unwrap().height - hit.h).abs() < 0.01);
                changing |= !s.transition.is_empty() && p.site.h > 11000.;
            }
            assert_eq!(changing, lod == Lod::Morph);
        }
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn streaming_contact_and_picking_follow_the_same_closed_mesh() {
        let mut s = Surface::new(EARTH, None);
        let mut p = demo(0.);
        p.site = Site {
            lat: 35.3606_f64.to_radians(),
            lon: 138.7274_f64.to_radians(),
            h: 10000.,
        };
        p.pitch = -std::f64::consts::FRAC_PI_2;
        let mut blended = false;
        for _ in 0..80 {
            s.update(p);
            if !s.transition.is_empty() {
                if !blended || s.level == 8 && s.correction.abs() > 100. {
                    closed(&s);
                    let mut foot = p;
                    foot.site.h = s.ground + 1.7;
                    s.reproject(foot);
                    let hit = s.pick(foot, CENTER).unwrap();
                    assert!((hit.h - s.ground).abs() < 0.001);
                }
                blended = true;
            }
            if s.level == 8 && s.transition.is_empty() {
                break;
            }
            // Complete this scheduled batch between simulated frames.
            // Otherwise the number of blend steps depends on how many
            // decoder threads can run during an unpaced CPU-only update.
            for _ in 0..s.pending().min(UPLOAD_GROUPS) {
                let reply = s
                    .pipeline
                    .replies
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                s.accept(reply);
            }
        }
        assert!(blended && s.transition.is_empty() && s.level == 8);
        let h = s.ground;
        s.settle(p);
        assert_eq!(s.ground, h);
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn disabled_missing_and_truncated_detail_keep_base() {
        let p = demo(0.);
        let mut base = Surface::new(EARTH, None);
        base.settle(p);
        assert_eq!(base.level, 8);
        closed(&base);
        assert!(base.ground > 1000.);
        let path =
            std::env::temp_dir().join(format!("apsinaut-missing-{}.tiles", std::process::id()));
        let mut missing = Surface::new(EARTH, Some(&path));
        missing.settle(p);
        assert_eq!(missing.level, 9); // historic APS3 fallback

        // Keep the real directory, remove the body in an isolated copy.
        use std::io::{Read, Write};
        let mut file = std::fs::File::open(detail_path()).unwrap();
        let mut header = [0; 12];
        file.read_exact(&mut header).unwrap();
        let size = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let mut out = std::fs::File::create_new(&path).unwrap();
        out.write_all(&header).unwrap();
        std::io::copy(&mut file.take(size as u64), &mut out).unwrap();
        drop(out);
        let mut damaged = Surface::new(EARTH, Some(&path));
        std::fs::remove_file(&path).unwrap();
        damaged.settle(p);
        assert!(!damaged.failed.is_empty());
        assert_eq!(damaged.ground, missing.ground);
        assert_eq!(damaged.level, 9);
        closed(&damaged);
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn late_groups_cannot_cross_twenty_switches() {
        // Hold a real response until the new worker has queued the same
        // parent. Also deliver a same-body reply two generations late.
        let mut surface = Surface::new(EARTH, None);
        let mut p = demo(0.);
        p.site = crate::routes::landing(DRY);
        let key = Key::root(0);
        let mut delayed = None;
        for i in 0..20 {
            surface.update(p);
            assert!(surface.pipeline.pending.contains_key(&key));
            let weak = Arc::downgrade(&surface.source);
            let old = surface.pipeline.pending[&key].request;
            let reply = loop {
                let r = surface.pipeline.replies.recv().unwrap();
                if r.0 == old {
                    break r;
                }
            };
            assert!(reply.1.is_ok());
            let next = if i % 2 == 0 { DRY } else { EARTH };
            surface = Surface::new(next, None);
            assert!(weak.upgrade().is_none());
            for face in ROOTS {
                let tile = surface.tile(Key::root(face));
                assert_eq!(tile.points.len(), POINTS);
                assert!((tile.points[POINTS / 2].length() - next.shape.a).abs() < 30000.);
            }
            surface.update(p);
            assert_eq!(surface.query(p.site).unwrap().status, Readiness::Loading);
            surface.accept(reply);
            if let Some(stale) = delayed {
                surface.accept((stale, Err(io::ErrorKind::InvalidData.into())));
            }
            delayed = Some(old);
            assert!(surface.pipeline.pending.contains_key(&key));
            assert!(surface.cache.is_empty() && surface.failed.is_empty());
            let current = loop {
                let r = surface.pipeline.replies.recv().unwrap();
                if r.0.key == key {
                    break r;
                }
            };
            surface.accept(current);
            assert!(surface.cache.contains_key(&key));
            // Use a fresh view for the next round with pending root work.
            surface = Surface::new(next, None);
        }
    }

    #[test]
    fn procedural_floor_peak_and_seams() {
        let mut catalog = Catalog::default();
        catalog.extend("third,620000,18,1,0").unwrap();
        for body in [DRY, catalog.get("third").unwrap()] {
            let mut s = Surface::new(body, None);
            let mut p = crate::routes::route(0., body);
            p.site = crate::routes::landing(body);
            s.update(p);
            closed(&s);
            s.settle(p);
            let hit = s.query(p.site).unwrap();
            assert_eq!(hit.layer, body.layer);
            assert_eq!(hit.status, Readiness::Ready);
            assert_eq!(hit.level, 17);
            assert!(hit.cover == Cover::Land && (hit.height + 1450.).abs() < 0.001);
            assert!(hit.normal.dot(p.site.enu()[2]) > 0.999);
            closed(&s);
            p.site = body
                .shape
                .site(DVec3::new(1., 0.018, 0.005).normalize() * body.shape.a);
            s.settle(p);
            assert!(s.ground > 2400.);
            p.site = body.shape.site(DVec3::ONE.normalize() * body.shape.a);
            s.update(p);
            closed(&s);
            s.settle(p);
            closed(&s);
        }
    }
}
