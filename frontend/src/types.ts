export interface UserProfile {
  riderName: string;
  weightKg: number;
  bikeWeightKg: number;
  maxHr: number;
  restingHr: number;
  ftpWatts: number;
  autoPause: boolean;
  slopeIntensityPct: number;
  googleStreetViewApiKey: string;
  streetViewProvider: "panoramax" | "google";
  useSimulator: boolean;
  routesDir: string;
  weeklyGoalKm: number;
  remoteDebugEnabled?: boolean;
  remoteDebugUrl?: string;
  remoteDebugToken?: string;
}

export interface SensorState {
  trainerConnected: boolean;
  trainerName: string | null;
  hrConnected: boolean;
  hrName: string | null;
  scanning: boolean;
  simulatorActive: boolean;
  lastError: string | null;
  livePowerW: number;
  liveCadenceRpm: number;
  liveHrBpm: number | null;
  lastTrainerCommand: string | null;
  discoveredDevices?: string[];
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
  resumeDistanceM: number | null;
  profilePreview: ProfilePreviewPoint[];
  videoCachedLocal?: boolean;
  videoOptimized60fps?: boolean;
}

export interface SystemCapabilities {
  ffmpegAvailable: boolean;
  appVersion?: string;
  updaterSupported?: boolean;
}

export interface DebugLogSnapshot {
  log: string;
  filePath: string | null;
}

export interface UpdateCheckResult {
  supported: boolean;
  available: boolean;
  currentVersion: string;
  latestVersion: string | null;
  notes: string | null;
  pubDate: string | null;
}

export interface UpdateProgress {
  stage: string;
  downloadedBytes: number;
  totalBytes: number | null;
  progressPct: number;
  message: string;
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

export interface WorkoutBlock {
  label: string;
  durationSec: number;
  targetFtpPct: number;
  cadenceHintRpm: number | null;
}

export interface WorkoutPreset {
  id: string;
  name: string;
  description: string;
  category: string;
  totalDurationSec: number;
  blocks: WorkoutBlock[];
}

export interface ActiveWorkoutState {
  workoutId: string;
  workoutName: string;
  blockIndex: number;
  totalBlocks: number;
  blockLabel: string;
  blockElapsedSec: number;
  blockRemainingSec: number;
  blockDurationSec: number;
  targetWatts: number;
  cadenceHintRpm: number | null;
  nextBlockLabel: string | null;
  nextTargetWatts: number | null;
  biasPct: number;
  totalElapsedSec: number;
  totalDurationSec: number;
  completed: boolean;
  blocks: WorkoutBlock[];
}

export interface ExportedRideFile {
  filename: string;
  mimeType: string;
  content: string;
}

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
  power3sW: number;
  wattsPerKg: number;
  cadenceRpm: number;
  heartRateBpm: number | null;
  hrZone: number | null;
  gradePct: number;
  sentGradePct: number;
  upcomingGradePct: number;
  etaSec: number | null;
  kilojoules: number;
  autoPaused: boolean;
  pausedSec?: number;
  currentPauseSec?: number;
  pauseCount?: number;
  altitudeM: number;
  elevationGainSoFarM: number;
  vamMph: number | null;
  remainingElevationGainM: number;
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
  workout: ActiveWorkoutState | null;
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
  pausedSec?: number;
  pauseCount?: number;
  distanceM: number;
  elevationGainM: number;
  avgSpeedKmh: number;
  avgPowerW: number;
  maxPowerW: number;
  normalizedPowerW: number;
  kilojoules: number;
  avgCadenceRpm: number;
  avgHrBpm: number | null;
  maxHrBpm: number | null;
  hrZoneSec: [number, number, number, number, number];
  workoutName: string | null;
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
  status: "downloading" | "extracting" | "ready" | "error" | "cancelled";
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
