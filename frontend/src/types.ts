export interface UserProfile {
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

export interface SensorState {
  trainerConnected: boolean;
  trainerName: string | null;
  hrConnected: boolean;
  hrName: string | null;
  scanning: boolean;
  simulatorActive: boolean;
  lastError: string | null;
}

export interface ProfilePreviewPoint {
  distM: number;
  altM: number;
  gradePct: number;
}

export type RouteDifficulty = "plat" | "vallonne" | "montagne";
export type VisualMode = "video" | "streetview";

export interface RouteSummary {
  id: string;
  name: string;
  region: string;
  country: string;
  visualMode: VisualMode;
  distanceM: number;
  elevationGainM: number;
  maxGradePct: number;
  avgGradePct: number;
  difficulty: RouteDifficulty;
  estimatedMinutes: number;
  favorite: boolean;
  thumbnailUrl: string | null;
  bestTimeSec: number | null;
  rideCount: number;
  profilePreview: ProfilePreviewPoint[];
}

export interface RoutePoint {
  distM: number;
  lat: number;
  lon: number;
  altM: number;
  gradePct: number;
  bearingDeg: number;
  videoSec: number | null;
  panoUrl: string | null;
}

export interface RouteDetail extends RouteSummary {
  videoUrl: string | null;
  points: RoutePoint[];
  lastRideBest: RideRecord | null;
}

export type GhostConfig =
  | { mode: "none" }
  | { mode: "personalBest" }
  | { mode: "pacer"; targetWatts: number };

export type RideState = "idle" | "running" | "paused" | "finished";

export interface RideTelemetry {
  state: RideState;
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

export interface RideSample {
  elapsedSec: number;
  distanceM: number;
  speedKmh: number;
  powerW: number;
  cadenceRpm: number;
  heartRateBpm: number | null;
  gradePct: number;
  altitudeM: number;
}

export interface RideRecord {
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

export interface CatalogEntry {
  id: string;
  name: string;
  region: string;
  country: string;
  distanceM: number;
  elevationGainM: number;
  difficulty: RouteDifficulty;
  codec: string;
  sizeLabel: string;
  sourceName: string;
  pageUrl: string;
  downloadUrl: string | null;
  installed: boolean;
}

export interface DownloadProgress {
  catalogId: string;
  status: "downloading" | "extracting" | "ready" | "error";
  progressPct: number;
  message: string;
}

export interface SimulatorInput {
  powerW: number;
  cadenceRpm: number;
  heartRateBpm: number | null;
}

export type LiveEvent =
  | { type: "telemetry"; data: RideTelemetry }
  | { type: "sensors"; data: SensorState }
  | { type: "routesChanged" }
  | { type: "downloadProgress"; data: DownloadProgress };
