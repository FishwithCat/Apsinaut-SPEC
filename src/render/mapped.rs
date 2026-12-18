//! Regional textures, weather and water for the mapped material.
use super::*;
use std::io::{self, BufReader, Read};

// Fixed footprint, format and mip count for APS1. Decode with a strict
// bound and verify each chain before publishing either texture.
fn chain(
    reader: &mut impl io::BufRead,
    width: usize,
    levels: usize,
    channels: usize,
) -> io::Result<Vec<u8>> {
    let size: usize = (0..levels).map(|i| (width >> i).pow(2) * channels).sum();
    let mut data = vec![0; size];
    let mut decoder = flate2::bufread::ZlibDecoder::new(&mut *reader);
    decoder.read_exact(&mut data)?;
    if decoder.read(&mut [0])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut crc = [0; 4];
    reader.read_exact(&mut crc)?;
    if crc32fast::hash(&data) != u32::from_le_bytes(crc) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(data)
}

fn region(path: &std::path::Path) -> io::Result<[Vec<u8>; 2]> {
    crate::startup::mark("region_read");
    let mut input = BufReader::new(std::fs::File::open(path)?);
    let mut magic = [0; 4];
    input.read_exact(&mut magic)?;
    if &magic != b"APS1" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let color = chain(&mut input, 6144, 12, 4)?;
    let slope = chain(&mut input, 2048, 11, 2)?;
    if input.read(&mut [0])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    crate::startup::mark("region_decoded");
    Ok([color, slope])
}

impl Scene {
    pub(super) fn mapped(
        renderer: &Renderer,
        body: BodyDefinition,
        shader: &str,
        layers: &str,
        sun: TextureView,
        sampler: Sampler,
        compare: Sampler,
    ) -> Self {
        let Renderer {
            device,
            uniform,
            mesh,
            ..
        } = renderer;

        let map = |bytes: &[u8], format, levels| {
            let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            let mut data = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut data).unwrap();
            let channels = match info.color_type {
                png::ColorType::Rgba => 4,
                png::ColorType::Grayscale => 1,
                png::ColorType::GrayscaleAlpha => 2,
                _ => panic!("unsupported map"),
            };
            let mut start = 0;
            for level in 1..levels {
                let w = info.width as usize >> level;
                let h = info.height as usize >> level;
                let end = data.len();
                for y in 0..h {
                    for x in 0..w {
                        let base = start + (4 * y * w + 2 * x) * channels;
                        for c in 0..channels {
                            let sum: u16 = [0, 1, 2 * w, 2 * w + 1]
                                .iter()
                                .map(|i| data[base + i * channels + c] as u16)
                                .sum();
                            data.push(((sum + 2) / 4) as u8);
                        }
                    }
                }
                start = end;
            }
            renderer.texture_map(info.width, info.height, format, levels, &data)
        };
        crate::startup::mark("world_read");
        let options = crate::earth::options();
        // Overlap bounded, local APS1 inflation with unrelated map setup.
        let region_task = (options.regional && options.imagery).then(|| {
            let path = options.region_dir().join("hawaii.aps");
            std::thread::spawn(move || match region(&path) {
                Ok(data) => Some(data),
                Err(e) => {
                    eprintln!("{}: {e}, using base imagery", path.display());
                    None
                }
            })
        });
        let night_task = (options.orbit
            && options.lights
            && options.imagery
            && body.layer == crate::bodies::EARTH.layer)
            .then(|| {
                let path = options.assets.join("packs/orbit/night.aps4");
                std::thread::spawn(
                    move || match crate::earth::night(&path, body.layer.version) {
                        Ok(data) => Some(data),
                        Err(e) => {
                            eprintln!("{}: {e}, no night lights", path.display());
                            None
                        }
                    },
                )
            });
        let world = if !options.legacy
            && let Ok(maps) =
                crate::aps4::world(&options.assets.join("world.aps4"), body.layer.version)
        {
            renderer.texture_map(2700, 1350, FORMAT, 11, &maps)
        } else {
            map(crate::earth::WORLD, FORMAT, 1)
        };
        crate::startup::mark("islands_read");
        let maps = options.regional_maps();
        let [island, basalt, coast, slopes] = if let Some([island, basalt, coast, slopes]) = &maps {
            [
                map(island, FORMAT, 1),
                map(basalt, TextureFormat::Rgba8Unorm, 11),
                map(coast, TextureFormat::R8Unorm, 5),
                map(slopes, TextureFormat::Rgba8Unorm, 5),
            ]
        } else {
            std::array::from_fn(|_| {
                renderer.texture_map(1, 1, TextureFormat::Rgba8Unorm, 1, &[0; 4])
            })
        };
        crate::startup::mark("grain_weather");
        let grain = map(crate::earth::GRAIN, TextureFormat::Rgba8Unorm, 11);
        let water = options.water && body.environment.water_m.is_some();
        let cloudy = options.clouds && body.environment.clouds_km.is_some();
        // Disabled sampler slots alias the existing grain map. No wave
        // texture, weather maps, volume, integrals or history for absent layers.
        let waves = water.then(|| map(crate::earth::WAVES, TextureFormat::Rg8Unorm, 10));
        let repeat = device.create_sampler(&SamplerDescriptor {
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            address_mode_w: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Linear,
            ..Default::default()
        });
        let fronts = cloudy.then(|| map(crate::earth::FRONTS, TextureFormat::R8Unorm, 12));
        let weather = cloudy.then(|| map(crate::earth::BANKS, TextureFormat::Rgba8Unorm, 11));
        let coverage = cloudy.then(|| {
            if options.legacy_weather {
                map(crate::earth::COVERAGE, TextureFormat::R8Unorm, 12)
            } else {
                map(crate::earth::TRADES, TextureFormat::Rg8Unorm, 12)
            }
        });
        let volume = cloudy.then(|| {
            device
                .create_texture_with_data(
                    &renderer.queue,
                    &TextureDescriptor {
                        label: Some("cumulus"),
                        size: Extent3d {
                            width: 128,
                            height: 128,
                            depth_or_array_layers: 128,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: TextureDimension::D3,
                        format: TextureFormat::R8Unorm,
                        view_formats: &[],
                        usage: TextureUsages::TEXTURE_BINDING,
                    },
                    util::TextureDataOrder::LayerMajor,
                    crate::earth::BILLOWS,
                )
                .create_view(&Default::default())
        });
        let [patch, aspect] = region_task
            .and_then(|job| job.join().expect("region decoder"))
            .map(|[color, slope]| {
                [
                    renderer.texture_map(6144, 6144, TextureFormat::Rgba8Unorm, 12, &color),
                    renderer.texture_map(2048, 2048, TextureFormat::Rg8Unorm, 11, &slope),
                ]
            })
            .unwrap_or_else(|| {
                [
                    renderer.texture_map(1, 1, TextureFormat::Rgba8Unorm, 1, &[0; 4]),
                    renderer.texture_map(1, 1, TextureFormat::Rg8Unorm, 1, &[128; 2]),
                ]
            });
        crate::startup::mark("textures_staged");
        let oblique = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let layer = cloudy.then(|| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some("cloud integrals"),
                    size: Extent3d {
                        width: if renderer.reference_samples.is_some() {
                            WIDTH
                        } else {
                            WIDTH / 2
                        },
                        height: if renderer.reference_samples.is_some() {
                            HEIGHT
                        } else {
                            HEIGHT / 2
                        },
                        ..SIZE
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::Rgba16Float,
                    view_formats: &[],
                    usage: TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_SRC,
                })
                .create_view(&Default::default())
        });
        let method = options
            .cloud_mode
            .for_pass(renderer.reference_samples.is_some());
        let settings = format!(
            "{}const LEGACY_WEATHER:bool={};\n",
            method.shader(renderer.reference_samples),
            options.legacy_weather
        );
        let clouds = layer.as_ref().map(|_| {
            Pass::new(
                device,
                &[
                    include_str!("../frame.wgsl"),
                    layers,
                    &settings,
                    include_str!("../weather.wgsl"),
                    include_str!("../clouds.wgsl"),
                ]
                .concat(),
                TextureFormat::Rgba16Float,
                &[
                    uniform.as_entire_binding(),
                    BindingResource::TextureView(weather.as_ref().unwrap_or(&grain)),
                    BindingResource::Sampler(&repeat),
                    BindingResource::TextureView(&mesh.depth),
                    BindingResource::TextureView(coverage.as_ref().unwrap_or(&grain)),
                    BindingResource::TextureView(volume.as_ref().unwrap()),
                    BindingResource::TextureView(fronts.as_ref().unwrap_or(&grain)),
                ],
            )
        });
        crate::startup::mark("cloud_pipeline");
        let pages = pages::Pages::new(
            renderer,
            body.layer.version,
            patch.texture().width() > 1,
            maps.is_some(),
        );
        let atlas = pages.atlas.create_view(&Default::default());
        let mask = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("land and water"),
            contents: bytemuck::cast_slice(&body.hydrography().expect("mapped hydrography").words),
            usage: BufferUsages::STORAGE,
        });
        let landcover = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("land cover weights"),
            contents: bytemuck::cast_slice(&crate::earth::landcover().0),
            usage: BufferUsages::STORAGE,
        });
        crate::startup::mark("page_tables");
        let history = layer
            .as_ref()
            .filter(|_| method == CloudMode::History)
            .map(|raw| cloud::History::new(renderer, raw, &sampler, layers));
        let aerial = aerial::Aerial::new(renderer, body, &sun, &sampler);
        let night = night_task
            .and_then(|task| task.join().ok().flatten())
            .map(|data| renderer.texture_map(8192, 4096, TextureFormat::R8Unorm, 13, &data));
        let mut bindings = vec![
            uniform.as_entire_binding(),
            BindingResource::Sampler(&sampler),
            BindingResource::TextureView(&world),
            BindingResource::TextureView(&island),
            BindingResource::TextureView(&sun),
            BindingResource::TextureView(&mesh.normals),
            BindingResource::TextureView(&mesh.depth),
            BindingResource::TextureView(&mesh.contacts),
            BindingResource::TextureView(&mesh.cliffs),
            BindingResource::Sampler(&compare),
            BindingResource::TextureView(&basalt),
            BindingResource::TextureView(&coast),
            BindingResource::Sampler(&repeat),
            BindingResource::TextureView(&slopes),
            BindingResource::TextureView(waves.as_ref().unwrap_or(&grain)),
            BindingResource::TextureView(weather.as_ref().unwrap_or(&grain)),
            BindingResource::TextureView(
                history
                    .as_ref()
                    .map_or(layer.as_ref().unwrap_or(&grain), |h| &h.output),
            ),
            BindingResource::TextureView(coverage.as_ref().unwrap_or(&grain)),
            BindingResource::TextureView(&patch),
            BindingResource::TextureView(&aspect),
            BindingResource::Sampler(&oblique),
            BindingResource::TextureView(&atlas),
            pages.table.as_entire_binding(),
            mask.as_entire_binding(),
            landcover.as_entire_binding(),
            BindingResource::TextureView(&grain),
            BindingResource::TextureView(&aerial.table),
            BindingResource::TextureView(fronts.as_ref().unwrap_or(&grain)),
        ];
        let emission = if let Some(texture) = &night {
            bindings.push(BindingResource::TextureView(texture));
            include_str!("night.wgsl")
        } else {
            "fn emission(uv:vec2f,footprint:vec2f,day:f32,local:vec2f)->vec3f{return vec3f(0.);}"
        };
        let scene = Pass::new(
            device,
            &[
                shader,
                &settings,
                emission,
                include_str!("../weather.wgsl"),
                include_str!("pages.wgsl"),
                include_str!("../ground.wgsl"),
                include_str!("../aerial.wgsl"),
                include_str!("../earth.wgsl"),
            ]
            .concat(),
            FORMAT,
            &bindings,
        );

        crate::startup::mark("scene_pipeline");
        Self {
            body,
            surface: scene,
            pages: Some(pages),
            clouds: clouds.zip(layer),
            history,
            sunlight: Some(sun),
            aerial: Some(aerial),
        }
    }
}

#[test]
fn bounded_mip_chain() {
    use std::io::Write;
    let data = [17; 20]; // 2x2 RGBA and the final 1x1 level
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&data).unwrap();
    let mut bytes = z.finish().unwrap();
    bytes.extend(crc32fast::hash(&data).to_le_bytes());
    assert_eq!(chain(&mut bytes.as_slice(), 2, 2, 4).unwrap(), data);
    assert!(chain(&mut bytes.as_slice(), 2, 1, 4).is_err());
    assert!(chain(&mut &bytes[..bytes.len() - 1], 2, 2, 4).is_err());
    *bytes.last_mut().unwrap() ^= 1;
    assert!(chain(&mut bytes.as_slice(), 2, 2, 4).is_err());
}
