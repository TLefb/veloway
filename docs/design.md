# Veloway — Architecture & Design

## Vision

Veloway is a lightweight, subscription-free, French-first indoor cycling simulator designed for smart trainers (Bluetooth FTMS, e.g. **Tacx Flux 2**) and heart-rate monitors (Bluetooth HRS, e.g. **Polar H10**).

Target machine baseline: **Dell OptiPlex 3240 AIO** (Intel Core i5-6500, Intel HD Graphics 530, 16 GB RAM, Windows 10/11, built-in Bluetooth). Because the machine has no discrete GPU, Veloway avoids heavy 3D rendering entirely and relies on hardware-decoded 60 fps real-life video (Intel Quick Sync / DXVA2 via WebView2) plus a lightweight Street View / Panoramax panorama stage for arbitrary GPX routes.

## Goals & Non-Goals

- **Goals**
  - Zero-friction UX in French: launch, auto-connect to trainer & HR strap, pick a route card, ride.
  - Accurate, smooth elevation physics: clean slope filtering on raw GPX, power-driven virtual speed, smooth FTMS slope commands (`0x11`), meter-accurate video speed sync.
  - Dual visual modes sharing one unified route manifest:
    1. **Real-Life Video (RLV)**: local MP4 paired with calibrated distance-to-time & elevation table.
    2. **Street View (Vue rue)**: Panoramax (IGN / OpenStreetMap France, free, no API key) by default, with optional user-supplied Google Street View API key.
  - Local history & ghost racing: automatically stores rides locally, replays personal best as a ghost, plus configurable pacer (target watts or speed).
  - Automated route creation: built-in 1-click free community RLV catalog downloader + `veloway-cli` + ready-to-install Antigravity skill.
- **Non-Goals**
  - Live online multiplayer pelotons.
  - Structured ERG interval editors or external Strava/Garmin OAuth sync.
  - ANT+ dongle support (Bluetooth LE only for v1).

## Architecture

```text
veloway/
├── crates/veloway-core/   Pure Rust engine (physics, elevation, FTMS/HRS BLE, RLV/GPX/Panoramax, catalog, history/ghosts, ride loop)
├── crates/veloway-cli/    CLI route importer/builder (GPX, RLV, YouTube POV, Panoramax, catalog) + HTTP/WS bridge for web/E2E testing
├── src-tauri/             Thin Tauri 2 Windows/Desktop shell (WebView2, native BLE via veloway-core, live folder watcher)
├── frontend/              Vite + React + TypeScript UI (Barlow typography, Maillot Jaune cinema cockpit, strict Modern Web Guidance)
└── skills/veloway-routes/ Antigravity skill for automated route sourcing & generation
```

## Elevation & Physics Pipeline

1. **Import & Smoothing (`elevation.rs`)**
   - Calibrated RLV files (`.epm`, `.rlv`, `.xml`) keep their segment grades.
   - Raw GPX tracks are resampled uniformly every 20 m, smoothed via Savitzky-Golay (window 5–7 points, quadratic polynomial) to eliminate GPS vertical jitter while preserving climbs and total D+, and clamped to realistic road bounds `[-25%, +25%]`.
2. **Cycling Physics (`physics.rs`)**
   - Virtual speed is always computed from real trainer power (watts), rider + bike mass, exact 100% route grade, rolling resistance ($C_{rr} = 0.004$), and aerodynamic drag ($C_d A = 0.36\text{ m}^2$, $\rho = 1.225\text{ kg/m}^3$) via Newton-Raphson / sub-step integration at 10 Hz.
   - Gravity naturally accelerates the bike on descents even at 0 W.
3. **Trainer Resistance Control (`ftms.rs`, `engine.rs`)**
   - FTMS Control Point (`0x2AD9`) requests control (`0x00`) on connect, then sends *Set Indoor Bike Simulation Parameters* (`0x11`) at 1 Hz.
   - Sent grade is scaled by the user's *Intensité des côtes* preference (50% / 75% / 100%, default 100%), clamped to Flux 2 limits `[-5%, +16%]`, and rate-limited (`<= 1.5%/s`) so resistance changes feel progressive and natural.
   - Speed physics always uses the unscaled 100% grade so times and ghosts remain fair.
4. **Video & Panorama Synchronization**
   - `route.json` maps distance `dist_m` to `video_sec` (exact from RLV sync tables, or slope-weighted constant-power filming speed model for YouTube POV + GPX).
   - Video `playbackRate = clamp(rider_speed / local_filmed_speed, 0.25, 2.5)` with EMA smoothing and soft seek only when drift exceeds 0.6 s.
   - Street View mode resolves upcoming panoramas along the route heading (`view:azimuth` matching route bearing), preloads the next 3 frames, and animates a gentle forward zoom + crossfade synced to distance traveled.

## Route Storage Format

Each route lives in `<data_dir>/routes/<slug>/`:
- `route.json`: metadata (`id`, `name`, `region`, `country`, `visual_mode`, `distance_m`, `elevation_gain_m`, `max_grade_pct`, `avg_grade_pct`, `difficulty`, `video_file`, `thumbnail_file`, `points[]` with `dist_m`, `lat`, `lon`, `alt_m`, `grade_pct`, `video_sec`, `pano_url`).
- `video.mp4` (H.264 preferred for Intel HD 530 hardware decoding) when `visual_mode == "video"`.
- `thumb.jpg` or generated elevation/hero cover.

## Visual Direction

- Editorial European cycling instrument aesthetic (warm charcoal `#14171A`, matte asphalt `#1D2227`, alabaster `#F3F5F7`, Tour de France Maillot Jaune `#E8B923` signature accent).
- Typography: `Barlow` for clean French interface copy + `Barlow Condensed` tabular numerals for large cockpit telemetry.
- Zero AI-slop: no generic SaaS chrome, no neon gradients, no all-caps tracked eyebrows, no decorative icons.
- Native `<dialog>` modals with `showModal()`, `closedby="any"` + fallback, keyboard shortcuts (`Space` pause, `Escape` controls), full `:focus-visible` and `prefers-reduced-motion` support.
