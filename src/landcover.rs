//! Linear herbaceous, woody, bare and ice weights. The GPU reads the same
//! packed cells. Classification never overrides the separate water mask.
use crate::geo::Site;
use bevy_math::DVec4;

const WORLD: usize = 2700 * 1350;
const PATCH: usize = 1024 * 1024 + 2;
pub struct LandCover(pub Vec<u32>);

impl LandCover {
    pub fn decode(bytes: &[u8]) -> Self {
        let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let size = word(0) as usize;
        assert!(size <= 128 << 20 && size.is_multiple_of(4));
        let raw = crate::aps4::decompress(&bytes[8..], size).expect("installed land cover");
        assert_eq!(crc32fast::hash(&raw), word(4));
        let cells: Vec<_> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        assert_eq!(cells.len(), 1 + WORLD + cells[0] as usize * PATCH);
        Self(cells)
    }

    pub fn at(&self, p: Site) -> DVec4 {
        let (lon, lat) = (p.lon.to_degrees(), p.lat.to_degrees());
        let sample = |start: usize, width: usize, x: f64, y: f64| {
            let x = x.rem_euclid(width as f64);
            let row = |j: usize| {
                let cell = |i: usize| {
                    DVec4::from_array(self.0[start + j * width + i].to_le_bytes().map(f64::from))
                        / 255.
                };
                cell(x as usize).lerp(cell((x as usize + 1) % width), x.fract())
            };
            row(y as usize).lerp(row(y as usize + 1), y.fract())
        };
        let base = sample(
            1,
            2700,
            (lon + 180.) * 7.5 - 0.5,
            ((90. - lat) * 7.5 - 0.5).clamp(0., 1348.99999),
        );
        for i in 0..self.0[0] as usize {
            let start = 1 + WORLD + i * PATCH;
            let x = ((lon - f32::from_bits(self.0[start]) as f64 + 180.).rem_euclid(360.) - 180.)
                * 12000.;
            let y = (f32::from_bits(self.0[start + 1]) as f64 - lat) * 12000.;
            let margin = 511. - x.abs().max(y.abs());
            if margin > 0. {
                let local = sample(start + 2, 1024, x + 511.5, y + 511.5);
                let t = (margin / 80.).min(1.);
                return base + (local - base * local.element_sum()) * (t * t * (3. - 2. * t));
            }
        }
        base
    }
}

#[cfg(all(test, feature = "earth-data"))]
#[test]
fn classes_and_continuous_edges() {
    let grid = crate::earth::landcover();
    let at = |lat: f64, lon: f64| {
        grid.at(Site {
            lat: lat.to_radians(),
            lon: lon.to_radians(),
            h: 0.,
        })
    };
    assert!(at(47.4, 106.5).x > 0.9);
    assert!(at(-2.8, -60.2).y > 0.9);
    assert!(at(23.2, 12.2).z > 0.9);
    assert!(at(27.9881, 86.925).w > 0.9);
    for x in [-180., 106.5 - 511. / 12000., 106.5 + 511. / 12000.] {
        assert!(at(47.4, x - 1e-8).distance(at(47.4, x + 1e-8)) < 0.0001);
    }
    assert_eq!(at(0., -180.), at(0., 180.));
}
