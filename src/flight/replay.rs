//! Replay poses and manual sun vectors are always recorded body-fixed.
//! The extra columns describe the environment at that same instant.
use super::*;
use crate::planet::{Dataset, wrap};
use std::fs;

const LEGACY: &str =
    "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z";
pub(super) const PHOTO_HEADER: &str = "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z,ev,hfov_deg,clear";
const TAGGED: &str = "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z,ev,hfov_deg,clear,body,version";
pub const HEADER: &str = "seconds,latitude_rad,longitude_rad,height_m,yaw_rad,pitch_rad,sun_x,sun_y,sun_z,ev,hfov_deg,clear,body,version,replay_version,sim_seconds,rate,paused,frame,lighting,seed,cut";

fn seed(body: BodyDefinition) -> u32 {
    match body.layer.dataset {
        Dataset::Relief { seed } => seed,
        Dataset::Survey => crate::weather::SEED, // installed weather textures, scripts/weather.py
        Dataset::Analytic => 0,
    }
}

pub fn write_sample(out: &mut impl Write, t: f64, p: Pose, body: BodyDefinition) -> io::Result<()> {
    Sample::fixed(t, p, body).write(out)
}

pub fn write_moving(
    out: &mut impl Write,
    t: f64,
    p: Pose,
    body: BodyDefinition,
    seconds: f64,
) -> io::Result<()> {
    let mut sample = Sample::fixed(t, p, body);
    sample.clock.paused = false;
    sample.clock.seconds = seconds;
    sample.write(out)
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub t: f64,
    pub pose: Pose,
    pub body: BodyDefinition,
    pub clock: Clock,
    pub cut: u64,
}

impl Sample {
    pub fn fixed(t: f64, pose: Pose, body: BodyDefinition) -> Self {
        Self {
            t,
            pose,
            body,
            clock: Clock::default(),
            cut: 0,
        }
    }
    pub fn write(self, out: &mut impl Write) -> io::Result<()> {
        let Self {
            t,
            pose: p,
            body,
            clock,
            cut,
        } = self;
        let Site { lat, lon, h } = p.site;
        writeln!(
            out,
            "{t},{lat},{lon},{h},{},{},{},{},{},{},{},{},{},{},2,{},{},{},{},{},{},{cut}",
            p.yaw,
            p.pitch,
            p.sun.x,
            p.sun.y,
            p.sun.z,
            p.photo.ev,
            p.photo.hfov,
            p.photo.clear as u8,
            body.name(),
            body.layer.version,
            clock.seconds,
            clock.rate,
            clock.paused as u8,
            match clock.frame {
                Frame::Body => "body",
                Frame::Space => "space",
            },
            match clock.lighting {
                Lighting::Manual => "manual",
                Lighting::Relative { .. } => "relative",
                Lighting::Date => "date",
            },
            seed(body)
        )
    }
    fn resolve(&mut self) {
        let state = self
            .body
            .state(self.clock.seconds, self.clock.lighting, self.pose.sun);
        self.pose.sun = state.sun;
    }
}

pub struct Track(pub(super) Vec<Sample>);
impl Track {
    pub fn load(path: &str, catalog: &Catalog) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        Self::parse(&text, catalog)
    }

    pub fn tour(name: &str, body: BodyDefinition) -> Result<Self, String> {
        if matches!(name, "weather" | "sea") {
            if body != EARTH {
                return Err("weather and sea tours require Earth".into());
            }
            let sea = name == "sea";
            let mut pose = preset(body, if sea { 8 } else { 2 });
            if sea {
                pose.site.lon -= 0.14_f64.to_radians();
                pose.site.h = 52.;
                pose.pitch = -22_f64.to_radians();
            } else {
                pose.pitch = -33_f64.to_radians();
            }
            let mut start = Sample::fixed(0., pose, body);
            start.clock.paused = false;
            start.clock.rate = if sea { 1. } else { 60. };
            let mut hold = start;
            hold.t = 4.;
            hold.clock.seconds = hold.t * start.clock.rate;
            let mut end = hold;
            end.t = 8.;
            end.clock.seconds = end.t * start.clock.rate;
            let side = if sea { 35. } else { 2400. };
            end.pose.site.lon += side / (R * pose.site.lat.cos());
            return Ok(Self(vec![start, hold, end]));
        }
        if matches!(name, "day" | "spin") {
            let mut pose = preset(body, 4);
            pose.site.h = if body == EARTH {
                36e6
            } else {
                body.overview_height(HFOV, WIDTH as f64 / HEIGHT as f64)
            };
            let clock = Clock {
                seconds: crate::clock::parse_utc("2026-03-20T18:00:00Z").unwrap(),
                rate: 7200.,
                paused: false,
                frame: if name == "spin" {
                    Frame::Space
                } else {
                    Frame::Body
                },
                lighting: Lighting::Date,
            };
            let start = Sample {
                t: 0.,
                pose,
                body,
                clock,
                cut: 0,
            };
            let mut end = start;
            end.t = 12.;
            end.clock.seconds += end.t * clock.rate;
            if clock.frame == Frame::Space {
                end.pose.site.lon = wrap(
                    pose.site.lon + body.spin.angle(clock.seconds)
                        - body.spin.angle(end.clock.seconds),
                );
            }
            return Ok(Self(vec![start, end]));
        }
        let duration = match name {
            "sunset" => 12,
            "scan" => 20,
            _ => return Err(format!("unknown tour {name}")),
        };
        let mut samples = Vec::new();
        for i in 0..=duration * 30 {
            let t = i as f64 / 30.;
            let u = smooth(t / duration as f64);
            let mut p = preset(body, 5);
            if name == "sunset" {
                let up = p.site.enu()[2];
                let horizontal = (p.sun - up * up.dot(p.sun)).normalize();
                let (s, c) = (p.pitch + (2.34 - 4. * u).to_radians()).sin_cos();
                p.sun = horizontal * c + up * s;
            } else {
                p = preset(body, 6);
                p.site.h = 200_000. + 600_000. * u;
                let r = body
                    .environment
                    .atmosphere
                    .map_or(body.shape.a, |atm| atm.radius * 1000.);
                p.pitch = -(r / (r + p.site.h)).acos();
                p.yaw = (u - 0.5) * 1.4;
            }
            samples.push(Sample::fixed(t, p, body));
        }
        Ok(Self(samples))
    }

    pub(super) fn parse(text: &str, catalog: &Catalog) -> Result<Self, String> {
        let mut lines = text.lines();
        let header = match lines.next() {
            Some(h @ (LEGACY | PHOTO_HEADER | TAGGED | HEADER)) => h,
            _ => return Err("incorrect replay header".into()),
        };
        let mut samples = vec![];
        let mut last = -1.;
        for (i, line) in lines.enumerate() {
            let invalid = || format!("bad sample at line {}", i + 2);
            let (line, metadata) = if header == HEADER {
                let mut fields = line.rsplitn(9, ',').collect::<Vec<_>>();
                fields.reverse();
                let &[line, "2", seconds, rate, paused, frame, lighting, seed, cut] =
                    fields.as_slice()
                else {
                    return Err(invalid());
                };
                let clock = Clock {
                    seconds: seconds.parse().map_err(|_| invalid())?,
                    rate: rate.parse().map_err(|_| invalid())?,
                    paused: match paused {
                        "0" => false,
                        "1" => true,
                        _ => return Err(invalid()),
                    },
                    frame: match frame {
                        "body" => Frame::Body,
                        "space" => Frame::Space,
                        _ => return Err(invalid()),
                    },
                    ..Clock::default()
                };
                if !clock.valid() {
                    return Err(invalid());
                }
                (
                    line,
                    Some((
                        clock,
                        lighting,
                        seed.parse::<u32>().map_err(|_| invalid())?,
                        cut.parse::<u64>().map_err(|_| invalid())?,
                    )),
                )
            } else {
                (line, None)
            };
            let (line, body) = if matches!(header, TAGGED | HEADER) {
                let (line, version) = line.rsplit_once(',').ok_or_else(invalid)?;
                let (line, name) = line.rsplit_once(',').ok_or_else(invalid)?;
                let body = if name == CHECK.name() {
                    CHECK
                } else {
                    catalog.get(name)?
                };
                let version = version.parse::<u32>().map_err(|_| invalid())?;
                if version != body.layer.version && !(body == EARTH && version == 20261218) {
                    return Err(format!(
                        "dataset version mismatch for {name} at line {}",
                        i + 2
                    ));
                }
                (line, body)
            } else {
                (line, catalog.get(EARTH.name())?)
            };
            let v: Vec<f64> = line
                .split(',')
                .map(str::parse)
                .collect::<Result<_, _>>()
                .map_err(|_| invalid())?;
            let photo = match (&v[..], header == LEGACY) {
                ([_, _, _, _, _, _, _, _, _], true) => Photo::default(),
                ([_, _, _, _, _, _, _, _, _, ev, hfov, clear], false)
                    if (-4.0..=4.).contains(ev)
                        && (35.0..=90.).contains(hfov)
                        && matches!(*clear, 0.0 | 1.0) =>
                {
                    Photo {
                        ev: *ev,
                        hfov: *hfov,
                        clear: *clear == 1.,
                    }
                }
                _ => return Err(invalid()),
            };
            let &[t, lat, lon, h, yaw, pitch, x, y, z, ..] = v.as_slice() else {
                return Err(invalid());
            };
            let sun = DVec3::new(x, y, z);
            if !v.iter().all(|x| x.is_finite())
                || t <= last
                || (i == 0 && t != 0.)
                || lat.abs() > FRAC_PI_2
                || pitch.abs() > FRAC_PI_2
                || !(body.min_height + EYE_HEIGHT..=body.ceiling()).contains(&h)
                || (sun.length() - 1.).abs() > 1e-6
            {
                return Err(invalid());
            }
            let mut sample = Sample::fixed(
                t,
                Pose {
                    site: Site { lat, lon, h },
                    photo,
                    yaw,
                    pitch,
                    sun,
                },
                body,
            );
            if let Some((mut clock, lighting, expected, cut)) = metadata {
                // Each sample records the resolved sun, so it can be used as
                // a fresh anchor even when seeking across whole rotations.
                clock.lighting = match lighting {
                    "manual" => Lighting::Manual,
                    "relative" => Lighting::Relative {
                        epoch: clock.seconds,
                        sun,
                    },
                    "date" => Lighting::Date,
                    _ => return Err(invalid()),
                };
                if expected != seed(body) {
                    return Err(format!(
                        "seed mismatch for {} at line {}",
                        body.name(),
                        i + 2
                    ));
                }
                sample.clock = clock;
                sample.cut = cut;
            }
            samples.push(sample);
            last = t;
        }
        if samples.is_empty() {
            return Err("empty replay".into());
        }
        Ok(Self(samples))
    }
    pub fn write_at(&self, out: &mut impl Write, t: f64, pose: Pose) -> io::Result<()> {
        Sample {
            t,
            pose,
            ..self.at(t)
        }
        .write(out)
    }
    pub fn duration(&self) -> f64 {
        self.0.last().unwrap().t
    }
    pub fn body(&self, t: f64) -> BodyDefinition {
        self.0[self.0.partition_point(|x| x.t <= t).saturating_sub(1)].body
    }
    pub(crate) fn seconds(&self, t: f64) -> f64 {
        self.at(t).clock.seconds
    }
    pub(crate) fn sample(&self, t: f64) -> Pose {
        let mut s = self.at(t);
        s.resolve();
        s.pose
    }
    pub(super) fn at(&self, t: f64) -> Sample {
        let j = self.0.partition_point(|x| x.t <= t);
        let mut s = self.0[j.saturating_sub(1)];
        let Some(&next) = self.0.get(j) else { return s };
        if t <= s.t {
            return s;
        }
        let u = (t - s.t) / (next.t - s.t);
        let start = s.clock.seconds;
        let dt = t - s.t;
        s.t = t;
        let space = s.clock.frame == Frame::Space;
        let spin = s.body.spin;
        if next.body != s.body || next.cut != s.cut {
            // Hold the old camera and advance only the old clock up to a cut.
            s.clock.advance(dt, &mut 0.);
            if space {
                s.pose.site.lon =
                    wrap(s.pose.site.lon + spin.angle(start) - spin.angle(s.clock.seconds));
            }
            return s;
        }
        s.clock.seconds += (next.clock.seconds - start) * u;
        let a = s.pose;
        let mut b = next.pose;
        if space {
            // Express both endpoints in the first sample's basis. A sparse
            // track may span multiple entire turns between adjacent keys.
            b.site.lon += spin.angle(next.clock.seconds) - spin.angle(start);
        }
        let lerp = |a: f64, b: f64| a + (b - a) * u;
        let angle = |a: f64, b: f64| a + u * (b - a).sin().atan2((b - a).cos());
        let (site, yaw) = if a.site.lat.abs() > 80_f64.to_radians()
            && a.site.lat * b.site.lat > 0.
            && b.site.lat.abs() > 80_f64.to_radians()
        {
            // Longitude and yaw are individually singular at a pole.
            // Interpolate both headings in the same transported basis.
            let site = a.site.along_arc(b.site, u);
            let mut left = a;
            let mut right = b;
            left.move_to(site);
            right.move_to(site);
            (site, angle(left.yaw, right.yaw))
        } else {
            (
                Site {
                    lat: lerp(a.site.lat, b.site.lat),
                    lon: angle(a.site.lon, b.site.lon),
                    h: lerp(a.site.h, b.site.h),
                },
                angle(a.yaw, b.yaw),
            )
        };
        s.pose = Pose {
            site,
            photo: Photo {
                ev: lerp(a.photo.ev, b.photo.ev),
                hfov: lerp(a.photo.hfov, b.photo.hfov),
                clear: a.photo.clear,
            },
            yaw,
            pitch: lerp(a.pitch, b.pitch),
            sun: if s.clock.lighting == next.clock.lighting {
                a.sun.lerp(b.sun, u).try_normalize().unwrap_or(a.sun)
            } else {
                a.sun
            },
        };
        if space {
            s.pose.site.lon =
                wrap(s.pose.site.lon + spin.angle(start) - spin.angle(s.clock.seconds));
        }
        s
    }
}
