# Veloway IPC & HTTP/WS API Contract

All payloads serialize as JSON with `camelCase` keys (`#[serde(rename_all = "camelCase")]`).
Both Tauri commands (`invoke(...)` / `listen(...)`) and `veloway-cli serve` (`/api/...` + `/ws`) expose the exact same types.

## Data Types

### `UserProfile`
```ts
interface UserProfile {
  riderName: string;
  weightKg: number;
  bikeWeightKg: number;
  maxHr: number;
  restingHr: number;
  slopeIntensityPct: number;
  googleStreetViewApiKey: string;
  streetViewProvider: "panoramax" | "google";
  useSimulator: boolean;
  routesDir: string;
}
```

### `SensorState`
```ts
interface SensorState {
  trainerConnected: boolean;
  trainerName: string | null;
  hrConnected: boolean;
  hrName: string | null;
  scanning: boolean;
  simulatorActive: boolean;
  lastError: string | null;
}
```

### `RouteSummary`
```ts
interface RouteSummary {
  id: string;
  name: string;
  region: string;
  country: string;
  visualMode: "video" | "streetview";
  distanceM: number;
  elevationGainM: number;
  maxGradePct: number;
  avgGradePct: number;
  difficulty: "plat" | "vallonne" | "montagne";
  estimatedMinutes: number;
  favorite: boolean;
  thumbnailUrl: string | null;
  bestTimeSec: number | null;
  rideCount: number;
  profilePreview: { distM: number; altM: number; gradePct: number }[];
}
```

### `RoutePoint` & `RouteDetail`
```ts
interface RoutePoint {
  distM: number;
  lat: number;
  lon: number;
  altM: number;
  gradePct: number;
  bearingDeg: number;
  videoSec: number | null;
  panoUrl: string | null;
}

interface RouteDetail extends RouteSummary {
  videoUrl: string | null;
  points: RoutePoint[];
  lastRideBest: RideRecord | null;
}
```

### `GhostConfig`
```ts
type GhostConfig =
  | { mode: "none" }
  | { mode: "personalBest" }
  | { mode: "pacer"; targetWatts: number };
```

### `RideTelemetry` (pushed at ~10 Hz over Tauri event `veloway:telemetry` / WS)
```ts
interface RideTelemetry {
  state: "idle" | "running" | "paused" | "finished";
  routeId: string | null;
  elapsedSec: number;
  distanceM: number;
  remainingM: number;
  progressPct: number;
  speedKmh: number;
  powerW: number;
  cadenceRpm: number;
  heartRateBpm: number | null;
  hrZone: number | null;
  gradePct: number;
  sentGradePct: number;
  altitudeM: number;
  elevationGainSoFarM: number;
  lat: number;
  lon: number;
  bearingDeg: number;
  videoTargetSec: number | null;
  videoPlaybackRate: number;
  currentPanoUrl: string | null;
  nextPanoUrls: string[];
  ghostDistanceM: number | null;
  ghostDeltaSec: number | null;
  avgSpeedKmh: number;
  avgPowerW: number;
  avgHrBpm: number | null;
  maxHrBpm: number | null;
}
```

### `RideRecord` (saved locally in `history.json` & returned on finish)
```ts
interface RideSample {
  elapsedSec: number;
  distanceM: number;
  speedKmh: number;
  powerW: number;
  cadenceRpm: number;
  heartRateBpm: number | null;
  gradePct: number;
  altitudeM: number;
}

interface RideRecord {
  id: string;
  routeId: string;
  routeName: string;
  startedAtIso: string;
  durationSec: number;
  distanceM: number;
  elevationGainM: number;
  avgSpeedKmh: number;
  avgPowerW: number;
  maxPowerW: number;
  avgHrBpm: number | null;
  maxHrBpm: number | null;
  isPersonalBest: boolean;
  previousBestSec: number | null;
  samples: RideSample[];
}
```

### `CatalogEntry` & `DownloadProgress`
```ts
interface CatalogEntry {
  id: string;
  name: string;
  region: string;
  country: string;
  distanceM: number;
  elevationGainM: number;
  difficulty: "plat" | "vallonne" | "montagne";
  codec: string;
  sizeLabel: string;
  sourceName: string;
  pageUrl: string;
  downloadUrl: string | null;
  installed: boolean;
}

interface DownloadProgress {
  catalogId: string;
  status: "downloading" | "extracting" | "ready" | "error";
  progressPct: number;
  message: string;
}
```

## Commands / HTTP Endpoints

| Tauri Command | HTTP Method & Path | Payload / Response |
|---|---|---|
| `get_profile` | `GET /api/profile` | `UserProfile` |
| `save_profile` | `PUT /api/profile` | body: `UserProfile` → `UserProfile` |
| `get_sensor_state` | `GET /api/sensors` | `SensorState` |
| `scan_sensors` | `POST /api/sensors/scan` | `SensorState` |
| `set_simulator_input` | `POST /api/simulator/input` | `{ powerW: number, cadenceRpm: number, heartRateBpm: number \| null }` → `void` |
| `list_routes` | `GET /api/routes` | `RouteSummary[]` |
| `get_route` | `GET /api/routes/:id` | `RouteDetail` |
| `toggle_favorite` | `POST /api/routes/:id/favorite` | `RouteSummary` |
| `delete_route` | `DELETE /api/routes/:id` | `void` |
| `start_ride` | `POST /api/ride/start` | `{ routeId: string, ghost: GhostConfig }` → `RideTelemetry` |
| `pause_ride` | `POST /api/ride/pause` | `RideTelemetry` |
| `resume_ride` | `POST /api/ride/resume` | `RideTelemetry` |
| `set_slope_intensity` | `POST /api/ride/slope-intensity` | `{ pct: number }` → `void` |
| `finish_ride` | `POST /api/ride/finish` | `RideRecord` |
| `get_telemetry` | `GET /api/ride/telemetry` | `RideTelemetry` |
| `list_history` | `GET /api/history` | `RideRecord[]` |
| `fetch_catalog` | `GET /api/catalog` | `CatalogEntry[]` |
| `install_catalog_route` | `POST /api/catalog/install` | `{ catalogId: string }` → `RouteSummary` |
| `import_gpx_streetview` | `POST /api/routes/import-gpx` | `{ name: string, region: string, gpxContent: string }` → `RouteSummary` |
| (static media) | `GET /media/:routeId/:filename` | Streams `video.mp4` (with HTTP Range support!) or `thumb.jpg` |
| (live events) | `WS /ws` | Pushes `{ type: "telemetry", data: RideTelemetry }`, `{ type: "sensors", data: SensorState }`, `{ type: "routesChanged" }`, `{ type: "downloadProgress", data: DownloadProgress }` |
