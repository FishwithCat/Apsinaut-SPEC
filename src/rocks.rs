//! Deterministic scatter on the finest triangles. Only the shape is synthetic.
//! Each anchor is in double-precision ECEF and belongs to exactly one tile.
use crate::tiles::{N, SIDE};
use bevy_math::DVec3;

#[derive(Clone)]
pub struct Rock {
    pub center: DVec3,
    pub radius: f32,
    pub shape: [f32; 4],
}

pub fn scatter(points: &[DVec3], x: u32, y: u32) -> Vec<Rock> {
    let mut state = x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b);
    let mut rand = || {
        state = state.wrapping_mul(747796405).wrapping_add(2891336453);
        let n = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277803737);
        ((n >> 22) ^ n) as f32 * (1. / 4294967296.)
    };
    let mut rocks = vec![];
    for j in (1..N).step_by(2) {
        for i in (1..N).step_by(2) {
            let k = j * SIDE + i;
            let p = points[k];
            let up = p.normalize();
            // The fan centre is invariant under all stitch patterns. Keep
            // samples on perimeter fans there to avoid collapsed midpoints.
            let edge = i == 1 || j == 1 || i == N - 1 || j == N - 1;
            let stride = SIDE as isize;
            let neighbors = [
                1,
                1 + stride,
                stride,
                stride - 1,
                -1,
                -1 - stride,
                -stride,
                1 - stride,
            ];
            for _ in 0..if edge { 1 } else { 3 } {
                let n = (rand() * 8.) as usize % 8;
                let a = points[k.wrapping_add_signed(neighbors[n])] - p;
                let b = points[k.wrapping_add_signed(neighbors[(n + 1) % 8])] - p;
                let t = rand() as f64;
                let r = if edge { 0. } else { rand().sqrt() as f64 };
                let center = p + r * (a * t + b * (1. - t));
                let normal = a.cross(b).normalize();
                if normal.dot(up).abs() < 0.75 || rand() < 0.21 {
                    continue;
                }
                let radius = 0.014 + 0.078 * rand().powi(2) + 0.31 * rand().powi(15);
                let (s, c) = (rand() * std::f32::consts::TAU).sin_cos();
                rocks.push(Rock {
                    center,
                    radius,
                    shape: [s, c, 0.38 + 0.59 * rand(), rand()],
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

#[cfg(all(test, feature = "earth-data"))]
mod tests {
    use crate::{
        aps3::Aps3,
        bodies::{WGS84, detail_path},
        flight::demo,
        tiles::{Key, TileSource, indices},
    };

    #[test]
    fn anchors_survive_reload_and_stitching() {
        let key = Key::at(demo(0.).site.enu()[2], 20);
        let source = Aps3::open(crate::earth::BASE, WGS84, Some(&detail_path()));
        let tile = source.read(key).unwrap();
        let again = source.read(key).unwrap();
        assert!(tile.rocks.len() > 100);
        assert_eq!(tile.rocks.len(), again.rocks.len());
        for (a, b) in tile.rocks.iter().zip(&again.rocks) {
            assert_eq!(a.center, b.center);
            assert_eq!(a.radius, b.radius);
            assert_eq!(a.shape, b.shape);
        }
        for mask in [0, 15] {
            let pattern = indices(mask);
            for rock in &tile.rocks {
                let site = WGS84.site(rock.center);
                let ground = tile.ground(WGS84, site, &pattern).unwrap().0;
                assert!((site.h - ground).abs() < 1e-5);
            }
        }
    }
}
