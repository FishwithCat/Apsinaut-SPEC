//! A cut through six quadtrees. A cached group contains all four children,
// so replacing a parent is atomic even if the disk read fails halfway through.
use crate::{geo::*, tiles::*};
use bevy_math::DVec3;
use std::{
    collections::{BinaryHeap, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
};

pub const ORIGIN: Site = Site {
    lat: 19.403315589686887_f64.to_radians(),
    lon: (-155.29243806030556_f64).to_radians(),
    h: 0.,
};
pub const SPLITS: usize = 320;
const CAPACITY: usize = 768;
const IN_FLIGHT: usize = 32;
const ROOTS: [u8; 6] = [0, 1, 2, 3, 4, 5];

type Group = [Tile; 4];
type Reply = (Key, io::Result<Group>);

pub fn detail_path() -> PathBuf {
    let local = std::env::current_exe()
        .unwrap()
        .with_file_name("assets/detail.tiles");
    let macos = local.parent().unwrap().parent().unwrap();
    if macos.ends_with("Contents/MacOS") {
        macos
            .parent()
            .unwrap()
            .join("Resources/assets/detail.tiles")
    } else if local.exists() {
        local
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/detail.tiles")
    }
}

struct Bounds {
    center: DVec3,
    radius: f64,
    error: f64,
    high: f64,
    branch: bool,
}

struct View {
    eye: DVec3,
    axes: [DVec3; 3],
    horizon: f64,
    up: DVec3,
    pin: bool,
    slopes: [f64; 2],
    margins: [f64; 2],
    focal: f64,
}

impl View {
    fn new(p: Pose) -> Self {
        let tan = (p.photo.hfov.to_radians() * 0.5).tan();
        let slopes = [tan, tan * HEIGHT as f64 / WIDTH as f64].map(|s| (s * 1000.).ceil() / 1000.);
        Self {
            slopes,
            margins: slopes.map(|s| (s.hypot(1.) * 1000.).ceil() / 1000.),
            focal: 0.5 * WIDTH as f64 / tan,
            eye: p.site.ecef(WGS84),
            axes: p.camera(),
            up: p.site.enu()[2],
            horizon: (p.site.h * (12_800_000. + p.site.h)).sqrt(),
            pin: p.site.h < 11_000.,
        }
    }
    fn visible(&self, b: &Bounds) -> bool {
        let v = b.center - self.eye;
        let r = b.radius;
        if v.length() > self.horizon + (b.high * 12_810_000.).sqrt() + r + 200. {
            return false;
        }
        let [right, up, forward] = self.axes;
        let z = forward.dot(v);
        z >= -r
            && right.dot(v).abs() <= self.slopes[0] * z + self.margins[0] * r
            && up.dot(v).abs() <= self.slopes[1] * z + self.margins[1] * r
    }
    fn priority(&self, key: Key, b: &Bounds) -> u32 {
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
        if !self.visible(b) {
            return 0;
        }
        // Project the measured residual and chord sagitta at the near bound.
        let d = (self.eye.distance(b.center) - b.radius).max(1.);
        let pixels = self.focal * b.error / d;
        if pixels < 1.5 {
            0
        } else {
            (pixels as f32).to_bits()
        }
    }
}

struct Resident {
    children: Group,
    last: u64,
}

pub struct Surface {
    roots: [Tile; 6],
    bounds: HashMap<Key, Bounds>,
    cache: HashMap<Key, Resident>,
    requests: SyncSender<Key>,
    replies: Receiver<Reply>,
    pending: HashSet<Key>,
    failed: HashSet<Key>,
    splits: HashSet<Key>,
    pub patterns: [Vec<u32>; 16],
    pub visible: Vec<(Key, usize)>,
    pub casters: Vec<(Key, usize)>,
    pub ground: f64,
    pub level: u8,
    frame: u64,
}

impl Surface {
    pub fn new(path: Option<&Path>) -> Self {
        let mut source = Source::open(path);
        let roots = ROOTS.map(|i| source.read(Key::root(i)).expect("embedded root"));
        let bounds = source
            .entries
            .iter()
            .map(|(&k, e)| {
                let center = position(k.direction(N / 2, N / 2), (e.low + e.high) * 0.5);
                let scale = 1. / (1 << k.level) as f64;
                // The normalisation map on the cube face is 1-Lipschitz.
                let radius = 6_420_000. * std::f64::consts::SQRT_2 * scale + (e.high - e.low) * 0.5;
                let sag = (2. * R * scale / N as f64).powi(2) / (4. * R);
                let branch = source.entries.contains_key(&k.children()[0]);
                (
                    k,
                    Bounds {
                        center,
                        radius,
                        error: e.error + sag,
                        high: e.high,
                        branch,
                    },
                )
            })
            .collect();
        let (requests, rx) = mpsc::sync_channel::<Key>(IN_FLIGHT);
        let (tx, replies) = mpsc::channel();
        std::thread::Builder::new()
            .name("terrain".into())
            .spawn(move || {
                while let Ok(key) = rx.recv() {
                    let [a, b, c, d] = key.children();
                    let group = (|| {
                        Ok([
                            source.read(a)?,
                            source.read(b)?,
                            source.read(c)?,
                            source.read(d)?,
                        ])
                    })();
                    if tx.send((key, group)).is_err() {
                        break;
                    }
                }
            })
            .expect("terrain worker");
        Self {
            roots,
            bounds,
            cache: HashMap::new(),
            requests,
            replies,
            pending: HashSet::new(),
            failed: HashSet::new(),
            splits: HashSet::new(),
            patterns: std::array::from_fn(indices),
            visible: Vec::new(),
            casters: Vec::new(),
            ground: 0.,
            level: 0,
            frame: 0,
        }
    }

    fn accept(&mut self, (key, reply): Reply) {
        self.pending.remove(&key);
        match reply {
            Ok(children) => {
                self.cache.insert(
                    key,
                    Resident {
                        children,
                        last: self.frame,
                    },
                );
            }
            Err(e) => {
                eprintln!("terrain {key:?}: {e}, keeping parent");
                self.failed.insert(key);
            }
        }
    }

    pub fn tile(&self, key: Key) -> &Tile {
        if key.level == 0 {
            &self.roots[key.face as usize]
        } else {
            &self.cache[&key.parent()].children[((key.y % 2) * 2 + key.x % 2) as usize]
        }
    }

    // Splitting k requires all adjacent tiles at least as fine as k.
    // Prerequisites recurse only towards the roots. No partial replacement.
    fn split(&mut self, k: Key) -> bool {
        if self.splits.contains(&k) {
            return true;
        }
        if self.splits.len() >= SPLITS
            || self.failed.contains(&k)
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
        if self.pending.len() < IN_FLIGHT
            && !self.pending.contains(&k)
            && self.requests.try_send(k).is_ok()
        {
            self.pending.insert(k);
        }
        false
    }

    // The 16 m contact map has an 8*sqrt(2) m half-diagonal. Allow
    // extra room for texel snapping and the depth clip at +/-64 m.
    pub fn casts_contact(&self, k: Key, eye: DVec3, sun: DVec3) -> bool {
        let b = &self.bounds[&k];
        let delta = b.center - eye;
        delta.dot(sun).abs() <= 64.1 + b.radius
            && delta.cross(sun).length_squared() <= (11.4 + b.radius).powi(2)
    }

    fn mask(&self, k: Key) -> usize {
        if k.level == 0 {
            return 0;
        }
        let mut mask = 0;
        for (i, n) in k.neighbors().into_iter().enumerate() {
            if !self.splits.contains(&n.parent()) {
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
        } else if view.visible(&self.bounds[&k]) {
            self.visible.push((k, self.mask(k)));
        } else if k.level >= 11
            && view.eye.distance(self.bounds[&k].center) < 5200. + self.bounds[&k].radius
        {
            self.casters.push((k, self.mask(k)));
        }
    }

    fn contact(&self, p: Site) -> (f64, u8) {
        let up = p.enu()[2];
        let mut key = Key::at(up, 0);
        while self.splits.contains(&key) {
            key = Key::at(up, key.level + 1)
        }
        let sample = |k| self.tile(k).ground(p, &self.patterns[self.mask(k)]);
        if let Some(h) = sample(key) {
            return (h, key.level);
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
                        return (h, c.level);
                    }
                }
            } else if let Some(h) = sample(other) {
                return (h, other.level);
            }
        }
        (0., key.level)
    }

    pub fn update(&mut self, pose: Pose) {
        self.frame += 1;
        while let Ok(reply) = self.replies.try_recv() {
            self.accept(reply)
        }
        let view = View::new(pose);
        self.splits.clear();
        let mut heap = BinaryHeap::new();
        for k in ROOTS.map(Key::root) {
            heap.push((view.priority(k, &self.bounds[&k]), k));
        }
        while let Some((priority, k)) = heap.pop() {
            if priority == 0 || self.splits.len() >= SPLITS {
                break;
            }
            if self.split(k) {
                for c in k.children() {
                    let score = view.priority(c, &self.bounds[&c]);
                    if score > 0 {
                        heap.push((score, c))
                    }
                }
            }
        }
        if self.cache.len() > CAPACITY {
            let mut ages: Vec<_> = self.cache.values().map(|g| g.last).collect();
            let excess = ages.len() - CAPACITY;
            let cutoff = *ages.select_nth_unstable(excess).1;
            self.cache
                .retain(|_, g| g.last > cutoff || g.last == self.frame);
        }
        (self.ground, self.level) = self.contact(pose.site);
        self.reproject(pose);
    }

    pub fn reproject(&mut self, pose: Pose) {
        let view = View::new(pose);
        self.visible.clear();
        self.casters.clear();
        for root in ROOTS.map(Key::root) {
            self.visit(root, &view)
        }
    }

    // Wait only at initial placement and deterministic offline captures.
    pub fn settle(&mut self, pose: Pose) {
        loop {
            self.update(pose);
            if self.pending.is_empty() {
                break;
            }
            while !self.pending.is_empty() {
                let reply = self.replies.recv().expect("terrain worker");
                self.accept(reply);
            }
        }
    }

    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::demo;

    // Pair every emitted boundary segment by exact ECEF endpoints. This
    // checks the entire closed shell, including the hidden side and corners.
    fn closed(s: &Surface) {
        let mut leaves: Vec<_> = ROOTS.map(Key::root).into();
        let mut edges = HashMap::new();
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
        assert!(s.cache.len() <= CAPACITY && s.pending.len() <= IN_FLIGHT);
    }

    #[test]
    fn partial_and_settled_cuts_are_closed() {
        let mut s = Surface::new(Some(&detail_path()));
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
                    assert!((s.contact(p.site).0 - s.ground).abs() < 1e-6);
                }
                -90. => assert!((2700.0..2900.).contains(&s.ground)),
                _ => (),
            }
        }
    }

    #[test]
    fn disabled_missing_and_truncated_detail_keep_base() {
        let p = demo(0.);
        let mut base = Surface::new(None);
        base.settle(p);
        assert_eq!(base.level, 9);
        assert!(base.ground > 1000.);
        let path =
            std::env::temp_dir().join(format!("apsinaut-missing-{}.tiles", std::process::id()));
        let mut missing = Surface::new(Some(&path));
        missing.settle(p);
        assert_eq!(missing.ground, base.ground);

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
        let mut damaged = Surface::new(Some(&path));
        std::fs::remove_file(&path).unwrap();
        damaged.settle(p);
        assert!(!damaged.failed.is_empty());
        assert_eq!(damaged.ground, base.ground);
        assert_eq!(damaged.level, 9);
        closed(&damaged);
    }
}
