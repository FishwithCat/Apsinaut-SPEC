//! Visual-only jittered cells in the body's geodetic cube. The address
//! space is independent of the terrain quadtree and its current cut.
use crate::{geo::*, planet::*, surface::Surface, tiles::Key, water::Cover};
use bevy_math::DVec3;

pub const REACH: f64 = 48.;
const NEAR: f64 = 15.;
const PAD: f64 = 3.;

struct Rock {
    center: DVec3,
    radius: f32,
    shape: [f32; 4],
}

#[derive(Default)]
pub struct Field {
    generation: u64,
    eye: DVec3,
    near_cut: Vec<(Key, usize)>,
    far_cut: Vec<(Key, usize)>,
    changing: bool,
    near: Vec<Rock>,
    far: Vec<Rock>,
}

impl Field {
    pub fn instances(&mut self, s: &Surface, eye: Site) -> Vec<[[f32; 4]; 2]> {
        if eye.h - s.ground >= REACH {
            return vec![];
        }
        let pos = eye.ecef(s.body.shape);
        let moved = self.generation != s.generation || pos.distance_squared(self.eye) > PAD * PAD;
        if moved {
            self.eye = pos;
            self.generation = s.generation;
        }
        // A change in a distant stitch must not rebuild the dense field.
        let changing = s.changing().next().is_some();
        let dirty = moved || self.changing || changing;
        self.changing = changing;
        for (sparse, reach, cut, rocks) in [
            (false, NEAR, &mut self.near_cut, &mut self.near),
            (true, REACH, &mut self.far_cut, &mut self.far),
        ] {
            let current = s.nearby(self.eye, reach + PAD + 1.);
            if dirty || *cut != current {
                *cut = current;
                *rocks = scatter(s, self.eye, sparse);
            }
        }
        let mut instances = Vec::with_capacity(self.near.len() + self.far.len());
        for foliage in [false, true] {
            for (rocks, reach) in [(&self.near, NEAR), (&self.far, REACH)] {
                for r in rocks {
                    let delta = r.center - pos;
                    if (r.radius < 0.) == foliage && delta.length_squared() < reach * reach {
                        instances.push([delta.as_vec3().extend(r.radius).to_array(), r.shape]);
                    }
                }
            }
        }
        instances
    }
}

fn seed(body: BodyDefinition, face: u8, x: u32, y: u32) -> u32 {
    let mut hash = crc32fast::Hasher::new();
    hash.update(body.name().as_bytes());
    hash.update(&body.layer.version.to_le_bytes());
    if let Dataset::Relief { seed } = body.layer.dataset {
        hash.update(&seed.to_le_bytes())
    }
    hash.update(&[face]);
    hash.update(&x.to_le_bytes());
    hash.update(&y.to_le_bytes());
    hash.finalize()
}

fn scatter(s: &Surface, eye: DVec3, sparse: bool) -> Vec<Rock> {
    let body = s.body;
    let site = body.shape.site(eye);
    let up = site.enu()[2];
    // A second, sparse population of larger clumps carries the texture
    // into the middle distance without extending the dense near field.
    let (pitch, reach) = if sparse { (2.8, REACH) } else { (0.42, NEAR) };
    let count = (2. * body.shape.a / pitch).ceil();
    let radius = reach + PAD;
    let angle = radius / (body.shape.b.powi(2) / body.shape.a + site.h - radius);
    let mut rocks = vec![];
    // Project the enclosing angular box onto *every* intersecting face.
    // Half-open jittered cells give a single owner at seams and corners.
    for face in 0..6u8 {
        let axis = (face / 2) as usize;
        let sign = if face.is_multiple_of(2) { 1. } else { -1. };
        let d = sign * up[axis];
        if d + angle < up.abs().max_element() - angle {
            continue;
        }
        let interval = |v: f64| {
            let min = (v - angle) / (d + angle * (v - angle).signum());
            let max = (v + angle) / (d - angle * (v + angle).signum());
            let cell = |r: f64| ((r + 1.) * count * 0.5).clamp(0., count);
            cell(min).floor() as u32..cell(max).ceil() as u32
        };
        for y in interval(up[(axis + 2) % 3]) {
            for x in interval(up[(axis + 1) % 3]) {
                let mut state = seed(body, face | (u8::from(sparse) << 7), x, y);
                let mut rand = || {
                    state = state.wrapping_mul(747796405).wrapping_add(2891336453);
                    let n = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277803737);
                    f64::from((n >> 22) ^ n) / 4294967296.
                };
                let mut cube = [
                    sign,
                    (x as f64 + 0.05 + 0.9 * rand()) * 2. / count - 1.,
                    (y as f64 + 0.05 + 0.9 * rand()) * 2. / count - 1.,
                ];
                cube.rotate_right(axis);
                let point = DVec3::from_array(cube);
                let normal = point.normalize();
                // Gnomonic cell area decreases toward the cube corners.
                let rank = rand() * point.length().powi(3);
                if rank >= 1. || normal.distance_squared(up) > angle * angle {
                    continue;
                }
                let mut p = Site::from_normal(normal, 0.);
                let (density, foliage, woody) = body.scatter_weights(p);
                if rank >= density + foliage {
                    continue;
                }
                let Some(q) = s.query(p) else { continue };
                if q.cover != Cover::Land || q.normal.dot(normal) < 0.68 {
                    continue;
                }
                p.h = q.height;
                let center = p.ecef(body.shape);
                if eye.distance_squared(center) > radius * radius {
                    continue;
                }
                // Negative extent selects the tuft mesh. Local plants use
                // disjoint ranks, sharing the same contact and fade rules.
                let size = if sparse {
                    if rank >= density {
                        -(0.23 + 0.28 * rand()) * (1. + woody * 2.6)
                    } else {
                        0.09 + 0.25 * rand().powi(2)
                    }
                } else if rank >= density {
                    -(0.055 + 0.21 * rand().powi(2)) * (1. + woody * 2.8)
                } else {
                    let arid = (1. - p.lat.abs() / 0.65).clamp(0., 1.) * 0.54;
                    (0.014 + 0.085 * rand().powi(2) + 0.28 * rand().powi(15))
                        * (1. - 1.55 * arid).max(0.32)
                };
                let (sin, cos) = (rand() * std::f64::consts::TAU).sin_cos();
                rocks.push(Rock {
                    center,
                    radius: size as f32,
                    shape: [
                        sin,
                        cos,
                        (if sparse { -1. } else { 1. }) * (0.38 + 0.59 * rand()),
                        rand(),
                    ]
                    .map(|x| x as f32),
                });
            }
        }
    }
    rocks
}

// Three chipped rings and two caps. GPU instance attributes control rotation,
// proportions, shear, facet irregularity and colour.
pub fn shape() -> (Vec<[f32; 4]>, Vec<u32>) {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (z, r, twist) in [(-0.85, 0.71, 0.), (0.16, 1., 0.15), (0.74, 0.68, 0.41)] {
        for i in 0..7 {
            let (s, c) = (i as f32 * std::f32::consts::TAU / 7. + twist).sin_cos();
            vertices.push([c * r, s * r, z, vertices.len() as f32]);
        }
    }
    vertices.extend([[0., 0., -1., 21.], [0., 0., 0.93, 22.]]);
    for i in 0..7 {
        let j = (i + 1) % 7;
        for k in [0, 7] {
            let (a, b) = (i + k, j + k);
            indices.extend([a, b, a + 7, a + 7, b, b + 7]);
        }
        indices.extend([21, i, j, 22, i + 14, j + 14]);
    }
    (vertices, indices)
}

// Curved, tapered leaves. The same triangles cast and receive sunlight.
pub fn add_tuft(vertices: &mut Vec<[f32; 4]>, indices: &mut Vec<u32>) {
    for i in 0..19 {
        let a = i as f32 * 2.399963;
        let (s, c) = a.sin_cos();
        let r = (i as f32 + 1.) / 20.;
        let start = vertices.len() as u32;
        for (spread, width, h) in [(0.15, 0.025, -0.09), (0.43, 0.044, 0.51), (0.84, 0., 1.)] {
            for side in [-1., 1.] {
                vertices.push([
                    r * c * spread + s * side * width,
                    r * s * spread - c * side * width,
                    h * (1. - 0.56 * r * r),
                    i as f32,
                ]);
            }
        }
        indices.extend([0, 1, 2, 1, 3, 2, 2, 3, 4].map(|j| j + start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bodies::*;

    #[test]
    fn identity_version_face_and_coordinates_seed_the_field() {
        let mut other = DRY;
        other.layer.body = BodyId::new("twin");
        let mut update = DRY;
        update.layer.version += 1;
        let a = seed(DRY, 1, 2, 3);
        assert_eq!(a, seed(DRY, 1, 2, 3));
        for b in [
            seed(other, 1, 2, 3),
            seed(update, 1, 2, 3),
            seed(DRY, 0, 2, 3),
            seed(DRY, 1, 3, 2),
        ] {
            assert_ne!(a, b);
        }
    }

    #[test]
    fn metres_and_contact_on_a_small_body() {
        let mut surface = Surface::new(DRY, None);
        let mut p = crate::routes::preset(DRY, 1);
        surface.settle(p);
        p.site.h = surface.ground + 1.7;
        let mut field = Field::default();
        let a = field.instances(&surface, p.site);
        assert!((900..3300).contains(&a.len()));
        assert!(a.iter().all(|v| v[0][3] > 0.));
        let b = field.instances(
            &surface,
            Site {
                h: p.site.h + REACH,
                ..p.site
            },
        );
        assert!(b.is_empty());
        assert_eq!(a, field.instances(&surface, p.site));
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn anchored_across_cuts_camera_rebases_and_reload() {
        let mut field = Field::default();
        let mut reference = std::collections::HashMap::new();
        for path in [Some(detail_path()), None, Some(detail_path())] {
            let mut surface = Surface::new(EARTH, path.as_deref());
            let mut p = crate::routes::demo(0.);
            surface.settle(p);
            assert_eq!(surface.level, if path.is_some() { 20 } else { 8 });
            p.site.h = surface.ground + 1.7;
            let original = field.instances(&surface, p.site);
            assert!(original.len() > 100);
            let mut common = 0;
            let initial = reference.is_empty();
            for r in field.near.iter().chain(&field.far) {
                let site = WGS84.site(r.center);
                let q = surface.query(site).unwrap();
                assert!((site.h - q.height).abs() < 1e-5);
                let key = r.shape.map(f32::to_bits);
                if initial {
                    reference.insert(key, site);
                } else if let Some(previous) = reference.get(&key) {
                    assert!(
                        (previous.lat - site.lat).abs() < 1e-12
                            && (previous.lon - site.lon).abs() < 1e-12
                    );
                    common += 1;
                }
            }
            if !initial {
                assert!(common > 200)
            }
            let moved = WGS84.site(p.site.ecef(WGS84) + p.camera()[0] * 3.2);
            field.instances(&surface, moved);
            assert_eq!(original, field.instances(&surface, p.site));
        }
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn local_cover_changes_density_and_excludes_water() {
        let mut surface = Surface::new(EARTH, None);
        let mut field = Field::default();
        for (lat, lon, grass) in [
            (47.4_f64, 106.5_f64, true),
            (23.2, 12.2, false),
            (0., -135., false),
        ] {
            let mut p = Pose::new(100., -8.);
            p.site.lat = lat.to_radians();
            p.site.lon = lon.to_radians();
            surface.settle(p);
            p.site.h = surface.ground + 1.7;
            let instances = field.instances(&surface, p.site);
            assert_eq!(instances.is_empty(), lat == 0.);
            assert_eq!(
                instances.iter().filter(|r| r[0][3] < 0.).count() > 500,
                grass
            );
        }
    }
}
