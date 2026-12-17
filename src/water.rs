//! Shared, nearest-cell hydrography. No colour or elevation heuristics.
//! The packed layout is also read directly by the mapped fragment shader.
use crate::geo::Site;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    Unknown,
    Ocean,
    Land,
    Inland,
}
pub struct Mask {
    pub words: Vec<u32>,
}

impl Mask {
    pub fn decode(bytes: &[u8]) -> Self {
        let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let len = word(0) as usize;
        assert!(len <= 128 << 20 && len.is_multiple_of(4));
        let raw = crate::aps4::decompress(&bytes[12..], len).expect("installed hydrography");
        assert_eq!(crc32fast::hash(&raw), word(8));
        Self {
            words: raw
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_le_bytes)
                .collect(),
        }
    }

    pub fn at(&self, p: Site) -> Cover {
        let x = (p.lon.to_degrees() + 180.).rem_euclid(360.);
        let y = (90. - p.lat.to_degrees()).clamp(0., 180_f64.next_down());
        let mut page = self.words[y as usize * 360 + x as usize];
        if page & (1 << 30) != 0 {
            let at = (page & 0x3fff_ffff) as usize;
            let u = (x * 12000.) as i64 - self.words[at + 2] as i64;
            let v = (y * 12000.) as i64 - self.words[at + 3] as i64;
            if (0..2048).contains(&u) && (0..2048).contains(&v) {
                let i = (v * 2048 + u) as usize;
                page = self.words[self.words[at + 1] as usize + i / 8] >> (4 * (i % 8)) & 15;
            } else {
                page = self.words[at];
            }
        }
        let code = if page < 16 {
            page
        } else {
            let side = if page >> 31 == 1 { 2048 } else { 128 };
            let i = (y.fract() * side as f64) as usize * side + (x.fract() * side as f64) as usize;
            self.words[(page & 0x7fff_ffff) as usize + i / 8] >> (4 * (i % 8)) & 15
        };
        match code {
            1 => Cover::Ocean,
            2 => Cover::Land,
            3 | 4 => Cover::Inland,
            _ => Cover::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_is_not_sea_and_longitude_wraps() {
        let mut mask = Mask {
            words: vec![0; 360 * 180],
        };
        let mut p = Site {
            lat: 0.,
            lon: std::f64::consts::PI,
            h: 0.,
        };
        assert_eq!(mask.at(p), Cover::Unknown);
        mask.words[90 * 360] = 1;
        assert_eq!(mask.at(p), Cover::Ocean);
        p.lon = -p.lon;
        p.h = -100.;
        assert_eq!(mask.at(p), Cover::Ocean);
        p.lat = -std::f64::consts::FRAC_PI_2;
        assert_eq!(mask.at(p), Cover::Unknown);
    }

    #[cfg(feature = "earth-data")]
    #[test]
    fn signed_contact_and_pick_match_classified_water_and_land() {
        use crate::{bodies::EARTH, geo::*, surface::Surface};
        let mut s = Surface::new(EARTH, None);
        for (lat, lon, cover, low, high) in [
            (31.5_f64, 35.5_f64, Cover::Inland, -418.5, -418.3),
            (31.86, 35.46, Cover::Land, -260., -210.),
            (19.614, 110.951, Cover::Land, 1., 12.),
            (19.56, 111.01, Cover::Ocean, -0.01, 1.),
            (0., -135., Cover::Ocean, -0.01, 0.01),
        ] {
            let mut p = Pose::new(10000., -90.);
            p.site.lat = lat.to_radians();
            p.site.lon = lon.to_radians();
            s.settle(p);
            let hit = s.query(p.site).unwrap();
            assert_eq!(hit.cover, cover, "{lat} {lon}");
            assert!(
                (low..high).contains(&hit.height),
                "{lat} {lon} {}",
                hit.height
            );
            p.site.h = hit.height + 1.7;
            s.reproject(p);
            let picked = s.pick(p, CENTER).unwrap();
            assert!((picked.h - hit.height).abs() < 0.001);
            assert!(hit.normal.is_normalized());
        }
    }
}
