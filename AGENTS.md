# Apsinaut development principles

These guidelines apply to the entire repository. See the [MVP1 plan](PLAN-MVP1.md) for milestone scope and budgets, the [README](README.md) for build and usage instructions, and [docs](docs/) for measured results. Keep milestone progress, temporary workarounds, and individual benchmark results in the relevant plans and reports.

## Keep the Planet Engine offline by default

The installed base package must work on first launch with an empty cache and no network. Keep navigation from orbit to ground, terrain, lighting, procedural weather, surface detail, recording, and replay local. Apply this rule to every supported body. Core simulation must remain usable if a data provider disappears.

| Runtime configuration | Required behavior |
|---|---|
| Default or `--offline` | Use installed assets and verified cached data. Make zero network requests, including startup probes and update checks. `--offline` overrides `--remote` in either argument order. |
| Explicit `--remote URL` | Check installed data first, then the cache. Fetch missing APS4 terrain blocks from the configured mirror in the background. Never silently select a public endpoint. |
| Installed regional packs | Keep local enhancements available offline and outside cache eviction. Use packs for areas that must remain available after the cache is cleared. |

Keep network access in data providers. New imagery downloads, dataset updates, or live weather feeds must be optional and respect the same offline override. Document the local fallback for each. Fetching build dependencies or preparing source data is separate from running the packaged application.

## Evaluate visual quality in actual use

- Use ground, aerial, and orbital photographs to judge scale, lighting, color, and depth. Note differences in location, time, focal length, and weather. Distinguish surveyed terrain, remote sensing imagery, and procedural detail.
- Review the default real-time experience at normal speed before inspecting full-resolution stills and metrics. Assess visual quality, stability in motion, and performance separately. Keep visual review marked as pending until someone has tested the experience interactively, even if automated checks pass.
- Change only the variable under test. Hold the camera pose, flight path, field of view, exposure, sun direction, weather seed, and data version constant. Preserve the original views and clips that show failures. Label diagnostic views, clear-sky comparisons, high-resolution imagery toggles, and offline renders with higher sample counts. Do not hide defects by reframing the shot, reducing cloud cover, or lowering resolution.
- Use the same default real-time rendering path for interaction, screenshots, recordings, and benchmarks. Avoid special cases tied to camera presets, key presses, or timestamps. Apply regional enhancements according to geographic coordinates and data coverage.

| Regression scenario | What to inspect |
|---|---|
| G1 / G2 at ground level and under low sunlight | Foreground scale, rock contact with the ground, ridge silhouettes, contact shadows, and detail in backlit areas. |
| [A1](docs/m11/A1.csv) / [A2](docs/m11/A2.csv) turns and lateral movement | Cloud shading, slopes and coastlines visible through gaps, ocean reflections, and separation between sea and sky. Look for screen-fixed diagonal bands, blur, flicker, and ghosting. |
| O1 / O2 and orbital scans | The scale of cloud formations, their relationship to wind and terrain, cloud shadows, Earth's silhouette, and sunset gradients. Look for repeating patterns and abrupt brightness changes. |
| 120-second round trip and [intercontinental landing](docs/m12/landing.csv) | Cloud crossings in both directions, rapid turns back to the original view, level-of-detail transitions, target stability, landing position, and image stability after the camera stops. |

## Maintain consistency across scales and planetary bodies

- Keep the transition from ground level to a full planetary view continuous. Allow manual control at any time. Use the same sun direction and exposure for the atmosphere, clouds, ocean, and terrain. Derive clouds and their shadows from the same weather field. Anchor surface detail in body-fixed coordinates.
- Read each body's shape, data sources, materials, and optional environmental features from its definition. Keep Earth-specific projections, asset paths, and place names in the data or application layer. Support builds without Earth assets. Skip resource allocation and rendering passes for water, clouds, or atmosphere when the body lacks that feature.
- Use `f64`, meters, and radians on the CPU. Subtract the local origin in double precision before converting to `f32` for the GPU. Distinguish ellipsoidal height, elevation above sea level, and height above ground. Use the same visible terrain and water-surface rules for picking, ground following, and rendering. Support negative elevations.
- Select geometry detail by projected error and imagery detail by pixel footprint. Changes to materials, normals, or imagery must leave the collision surface unchanged. Keep parent tiles visible until finer data is ready. Prevent cracks at tile boundaries and holes in the surface.
- For future landing and contact physics, pin a locally available terrain version and resolution for the duration of contact. Late downloads, cache eviction, and visual LOD changes must never move a landed craft. Report unavailable precision through the [surface query](src/surface.rs).

## Stream and cache planetary data safely

- Never wait for network access on the first frame, interactive thread, or simulation tick. Bound requests, retries, and upload work. On timeout, corruption, or missing coverage, keep the best verified parent visible. Distinguish missing coverage from a valid zero elevation.
- For [APS4](src/aps4.rs), validate the dataset version, layer, HTTP 206 byte range, response length, and block checksums before publishing or caching data. Reject unexpected full-file responses. Publish cache files atomically.
- Respect `--cache DIR` and `--cache-mib`. A zero limit disables disk caching. A full or read-only cache must still allow rendering from verified memory and local assets. Evict only unpinned cache entries.
- Isolate caches by body, dataset, version, layer, and tile key. Check the view generation before accepting asynchronous results so stale requests cannot affect a newly selected body.
- Record sources, dates, licenses, attribution, coordinate systems, vertical datums, coverage, effective resolution, processing steps, and checksums in data manifests. Verify redistribution rights before shipping. Keep raw data, caches, build artifacts, and recordings out of Git.

## Verification and delivery

- Match verification to the scope of the change. For documentation-only changes, check links, commands, and consistency with the plan. Before delivering a code milestone, run these checks.

  ```sh
  cargo fmt --check
  cargo clippy --locked --all-targets -- -D warnings
  cargo test --release --locked
  cargo build --release --locked
  ```

- For engine, terrain, or data changes, retest Earth with the full package and with `--no-detail`, then test the dry body. Run `--verify-switches` and `cargo test --release --locked --no-default-features`. Preserve compatibility with older replay files. See [body isolation](docs/M1.0.md) and [navigation regression tests](docs/M1.2.md).
- For streaming, caching, or offline changes, build the release binary and run `python3 scripts/check_stream.py runs/stream-check` with a fresh output path. The [loopback test](scripts/check_stream.py) exercises cold, warm, and offline reads, damaged data, and server faults. Check zero requests in offline mode even with a mirror configured. Use a separate output path with `--metal` to compare rendered results. Follow the [streaming regression procedure](docs/M1.3.md) and report public-service latency separately.
- For rendering changes, save before-and-after screenshots from identical camera poses and recordings along identical paths. Follow the [visual review procedure](docs/M1.1.md) and use separate output directories to preserve baselines. Record the build, hardware, data version, and any settings omitted from replay files.
- Compare CPU, GPU, and total frame times at P50, P95, and P99 for each segment on the same hardware with the same real-time settings. Run benchmarks one at a time. Report offscreen timings and native window stalls separately. Evaluate results against the current plan's budgets and document visual trade-offs, untested cases, and remaining issues.
