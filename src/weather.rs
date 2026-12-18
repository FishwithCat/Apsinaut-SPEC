//! Analytic wind in the body's weather frame. The integral is bounded, so
//! neither a seek nor a long accelerated run needs a noise reset or a cache.
use bevy_math::{DVec2, DVec4};
use std::f64::consts::TAU;

pub const SEED: u32 = 5102019;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Weather {
    // Integrated surface motion and cloud-top differential, metres.
    pub drift: DVec4,
    // Instantaneous surface velocity (m/s), growth and billow phase.
    pub wind: DVec4,
}

impl Weather {
    pub fn at(seconds: f64, seed: u32) -> Self {
        let angle = |period: f64| TAU * (seconds % period) / period;
        let phase = f64::from(seed.wrapping_mul(2654435761)) * (TAU / 4294967296.);
        let trades = DVec2::from_angle(0.38 + 0.12 * phase.sin()) * -8.;
        let orbit = |period: f64, velocity: DVec2| {
            let v = DVec2::from_angle(angle(period)).rotate(velocity);
            ((velocity - v).perp() * (period / TAU), v)
        };
        let (base, wind) = orbit(7800., trades);
        let (gust, perturbation) = orbit(977., DVec2::from_angle(phase) * 1.4);
        let (shear, _) = orbit(503., 0.31 * trades + 0.18 * trades.perp());
        let motion = base + gust;
        let velocity = wind + perturbation;
        Self {
            drift: DVec4::new(motion.x, motion.y, shear.x, shear.y),
            wind: DVec4::new(
                velocity.x,
                velocity.y,
                (angle(1367.) + phase).sin(),
                (angle(419.) + phase).cos(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{Clock, MAX_RATE};

    #[test]
    fn integrated_wind_matches_velocity_across_wraps() {
        for t in [-6e9, -7800., 0., 503., 977., 7800., 6e9] {
            let w = Weather::at(t, SEED);
            let delta = Weather::at(t + 0.01, SEED).drift - Weather::at(t - 0.01, SEED).drift;
            assert!(
                (delta.truncate().truncate() / 0.02 - w.wind.truncate().truncate()).length()
                    < 0.001
            );
            assert_ne!(w, Weather::at(t, SEED + 1));
            assert!(w.drift.length() < 22000.);
        }
    }

    #[test]
    fn seek_pause_and_frame_rate() {
        for rate in [1., MAX_RATE] {
            for hz in [24, 30, 60, 144] {
                let mut c = Clock {
                    seconds: 6e9,
                    rate,
                    paused: false,
                    ..Default::default()
                };
                let mut residual = 0.;
                for _ in 0..hz * 5 {
                    c.advance(1. / f64::from(hz), &mut residual);
                }
                let direct = Weather::at(6e9 + 5. * rate, SEED);
                assert_eq!(Weather::at(c.seconds, SEED), direct);
                c.paused = true;
                c.advance(10., &mut residual);
                assert_eq!(Weather::at(c.seconds, SEED), direct);
            }
        }
    }
}
