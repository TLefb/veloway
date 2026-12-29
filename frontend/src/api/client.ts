import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  CatalogEntry,
  DebugLogSnapshot,
  DownloadProgress,
  ExportedRideFile,
  GhostConfig,
  LiveEvent,
  RideRecord,
  RideTelemetry,
  RouteDetail,
  RouteSummary,
  SensorState,
  SimulatorInput,
  SystemCapabilities,
  UpdateCheckResult,
  UpdateProgress,
  UserProfile,
  WorkoutPreset,
} from "../types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function resolveMediaUrl(url: string | null): string | null {
  if (!url) {
    return null;
  }
  if (!isTauriRuntime()) {
    return url;
  }
  if (
    url.startsWith("http://") ||
    url.startsWith("https://") ||
    url.startsWith("asset://") ||
    url.startsWith("blob:") ||
    url.startsWith("data:") ||
    url.startsWith("/media/")
  ) {
    return url;
  }
  return convertFileSrc(url);
}

async function httpJson<T>(
  path: string,
  init?: RequestInit
): Promise<T> {
  const response = await fetch(path, {
    headers: {
      "Content-Type": "application/json",
      ...(init?.headers ?? {}),
    },
    ...init,
  });

  if (!response.ok) {
    const detail = await response.text().catch(() => "");
    throw new Error(detail || `Erreur serveur (${response.status})`);
  }

  if (response.status === 204) {
    return undefined as T;
  }

  const text = await response.text();
  if (!text) {
    return undefined as T;
  }
  return JSON.parse(text) as T;
}

function extractFilenameFromHeader(
  disposition: string | null,
  fallback: string
): string {
  if (!disposition) {
    return fallback;
  }
  const utf8Match = disposition.match(/filename\*=UTF-8''([^;\s]+)/i);
  if (utf8Match?.[1]) {
    try {
      return decodeURIComponent(utf8Match[1]);
    } catch {
      return utf8Match[1];
    }
  }
  const quotedMatch = disposition.match(/filename="([^"]+)"/i);
  if (quotedMatch?.[1]) {
    return quotedMatch[1];
  }
  const bareMatch = disposition.match(/filename=([^;\s]+)/i);
  if (bareMatch?.[1]) {
    return bareMatch[1];
  }
  return fallback;
}

export const velowayApi = {
  getProfile(): Promise<UserProfile> {
    if (isTauriRuntime()) {
      return invoke<UserProfile>("get_profile");
    }
    return httpJson<UserProfile>("/api/profile");
  },

  saveProfile(profile: UserProfile): Promise<UserProfile> {
    if (isTauriRuntime()) {
      return invoke<UserProfile>("save_profile", { profile });
    }
    return httpJson<UserProfile>("/api/profile", {
      method: "PUT",
      body: JSON.stringify(profile),
    });
  },

  getSensorState(): Promise<SensorState> {
    if (isTauriRuntime()) {
      return invoke<SensorState>("get_sensor_state");
    }
    return httpJson<SensorState>("/api/sensors");
  },

  scanSensors(): Promise<SensorState> {
    if (isTauriRuntime()) {
      return invoke<SensorState>("scan_sensors");
    }
    return httpJson<SensorState>("/api/sensors/scan", {
      method: "POST",
    });
  },

  testTrainerResistance(): Promise<SensorState> {
    if (isTauriRuntime()) {
      return invoke<SensorState>("test_trainer_resistance");
    }
    return httpJson<SensorState>("/api/sensors/test-resistance", {
      method: "POST",
    });
  },

  setSimulatorInput(input: SimulatorInput): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>("set_simulator_input", {
        powerW: input.powerW,
        cadenceRpm: input.cadenceRpm,
        heartRateBpm: input.heartRateBpm,
      });
    }
    return httpJson<void>("/api/simulator/input", {
      method: "POST",
      body: JSON.stringify(input),
    });
  },

  listRoutes(): Promise<RouteSummary[]> {
    if (isTauriRuntime()) {
      return invoke<RouteSummary[]>("list_routes");
    }
    return httpJson<RouteSummary[]>("/api/routes");
  },

  getRoute(id: string): Promise<RouteDetail> {
    if (isTauriRuntime()) {
      return invoke<RouteDetail>("get_route", { id });
    }
    return httpJson<RouteDetail>(`/api/routes/${encodeURIComponent(id)}`);
  },

  toggleFavorite(id: string): Promise<RouteSummary> {
    if (isTauriRuntime()) {
      return invoke<RouteSummary>("toggle_favorite", { id });
    }
    return httpJson<RouteSummary>(
      `/api/routes/${encodeURIComponent(id)}/favorite`,
      { method: "POST" }
    );
  },

  deleteRoute(id: string): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>("delete_route", { id });
    }
    return httpJson<void>(`/api/routes/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  getSystemCapabilities(): Promise<SystemCapabilities> {
    if (isTauriRuntime()) {
      return invoke<SystemCapabilities>("get_system_capabilities");
    }
    return httpJson<SystemCapabilities>("/api/system/capabilities");
  },

  getDebugLog(): Promise<DebugLogSnapshot> {
    if (isTauriRuntime()) {
      return invoke<DebugLogSnapshot>("get_debug_log");
    }
    return httpJson<DebugLogSnapshot>("/api/system/debug-log");
  },

  checkForUpdate(): Promise<UpdateCheckResult> {
    if (isTauriRuntime()) {
      return invoke<UpdateCheckResult>("check_for_update");
    }
    return httpJson<UpdateCheckResult>("/api/system/update-check");
  },

  async installUpdate(): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>("install_update");
    }
    throw new Error(
      "Les mises à jour automatiques nécessitent l'application Windows Veloway."
    );
  },

  cacheRouteVideo(routeId: string): Promise<RouteSummary> {
    if (isTauriRuntime()) {
      return invoke<RouteSummary>("cache_route_video", {
        routeId,
      });
    }
    return httpJson<RouteSummary>(
      `/api/routes/${encodeURIComponent(routeId)}/cache-video`,
      {
        method: "POST",
        body: JSON.stringify({}),
      }
    );
  },

  cancelRouteVideo(routeId: string): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>("cancel_route_video", { routeId });
    }
    return httpJson<void>(
      `/api/routes/${encodeURIComponent(routeId)}/cancel-video`,
      {
        method: "POST",
      }
    );
  },

  listWorkouts(): Promise<WorkoutPreset[]> {
    if (isTauriRuntime()) {
      return invoke<WorkoutPreset[]>("list_workouts");
    }
    return httpJson<WorkoutPreset[]>("/api/workouts");
  },

  importZwoWorkout(
    filename: string,
    zwoContent: string
  ): Promise<WorkoutPreset> {
    if (isTauriRuntime()) {
      return invoke<WorkoutPreset>("import_zwo_workout", {
        filename,
        zwoContent,
      });
    }
    return httpJson<WorkoutPreset>("/api/workouts/import-zwo", {
      method: "POST",
      body: JSON.stringify({ filename, zwoContent }),
    });
  },

  startRide(
    routeId: string,
    ghost: GhostConfig,
    options?: { startDistanceM?: number; workoutId?: string | null }
  ): Promise<RideTelemetry> {
    const startDistanceM = options?.startDistanceM ?? 0;
    const workoutId = options?.workoutId ?? null;
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("start_ride", {
        routeId,
        ghost,
        startDistanceM,
        workoutId,
      });
    }
    return httpJson<RideTelemetry>("/api/ride/start", {
      method: "POST",
      body: JSON.stringify({ routeId, ghost, startDistanceM, workoutId }),
    });
  },

  setWorkoutBias(biasPct: number): Promise<RideTelemetry> {
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("set_workout_bias", { biasPct });
    }
    return httpJson<RideTelemetry>("/api/ride/workout-bias", {
      method: "POST",
      body: JSON.stringify({ biasPct }),
    });
  },

  skipWorkoutBlock(): Promise<RideTelemetry> {
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("skip_workout_block");
    }
    return httpJson<RideTelemetry>("/api/ride/workout-skip", {
      method: "POST",
    });
  },

  pauseRide(): Promise<RideTelemetry> {
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("pause_ride");
    }
    return httpJson<RideTelemetry>("/api/ride/pause", {
      method: "POST",
    });
  },

  resumeRide(): Promise<RideTelemetry> {
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("resume_ride");
    }
    return httpJson<RideTelemetry>("/api/ride/resume", {
      method: "POST",
    });
  },

  setSlopeIntensity(pct: number): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>("set_slope_intensity", { pct });
    }
    return httpJson<void>("/api/ride/slope-intensity", {
      method: "POST",
      body: JSON.stringify({ pct }),
    });
  },

  finishRide(): Promise<RideRecord> {
    if (isTauriRuntime()) {
      return invoke<RideRecord>("finish_ride");
    }
    return httpJson<RideRecord>("/api/ride/finish", {
      method: "POST",
    });
  },

  getTelemetry(): Promise<RideTelemetry> {
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("get_telemetry");
    }
    return httpJson<RideTelemetry>("/api/ride/telemetry");
  },

  listHistory(): Promise<RideRecord[]> {
    if (isTauriRuntime()) {
      return invoke<RideRecord[]>("list_history");
    }
    return httpJson<RideRecord[]>("/api/history");
  },

  deleteHistoryEntry(id: string): Promise<RideRecord[]> {
    if (isTauriRuntime()) {
      return invoke<RideRecord[]>("delete_history_entry", { id });
    }
    return httpJson<RideRecord[]>(`/api/history/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  async exportRide(
    rideId: string,
    format: "gpx" | "tcx"
  ): Promise<ExportedRideFile> {
    if (isTauriRuntime()) {
      return invoke<ExportedRideFile>("export_ride", { rideId, format });
    }
    const response = await fetch(
      `/api/history/${encodeURIComponent(rideId)}/export?format=${encodeURIComponent(format)}`
    );
    if (!response.ok) {
      const detail = await response.text().catch(() => "");
      throw new Error(detail || `Erreur export (${response.status})`);
    }
    const contentType = response.headers.get("Content-Type") ?? "";
    if (contentType.includes("application/json")) {
      return (await response.json()) as ExportedRideFile;
    }
    const fallbackName = `veloway-${rideId}.${format}`;
    const filename = extractFilenameFromHeader(
      response.headers.get("Content-Disposition"),
      fallbackName
    );
    const content = await response.text();
    const mimeType =
      contentType ||
      (format === "gpx"
        ? "application/gpx+xml;charset=utf-8"
        : "application/vnd.garmin.tcx+xml;charset=utf-8");
    return { filename, mimeType, content };
  },

  fetchCatalog(): Promise<CatalogEntry[]> {
    if (isTauriRuntime()) {
      return invoke<CatalogEntry[]>("fetch_catalog");
    }
    return httpJson<CatalogEntry[]>("/api/catalog");
  },

  installCatalogRoute(catalogId: string): Promise<RouteSummary> {
    if (isTauriRuntime()) {
      return invoke<RouteSummary>("install_catalog_route", { catalogId });
    }
    return httpJson<RouteSummary>("/api/catalog/install", {
      method: "POST",
      body: JSON.stringify({ catalogId }),
    });
  },

  importGpxStreetView(
    name: string,
    region: string,
    gpxContent: string
  ): Promise<RouteSummary> {
    if (isTauriRuntime()) {
      return invoke<RouteSummary>("import_gpx_streetview", {
        name,
        region,
        gpxContent,
      });
    }
    return httpJson<RouteSummary>("/api/routes/import-gpx", {
      method: "POST",
      body: JSON.stringify({ name, region, gpxContent }),
    });
  },
};

export function subscribeLiveEvents(
  handler: (event: LiveEvent) => void,
  onUpdateProgress?: (progress: UpdateProgress) => void,
  onReconnect?: () => void
): () => void {
  if (isTauriRuntime()) {
    let active = true;
    const unlisteners: UnlistenFn[] = [];

    const register = async () => {
      const registrations: Promise<UnlistenFn>[] = [
        listen<RideTelemetry>("veloway:telemetry", (e) => {
          handler({ type: "telemetry", data: e.payload });
        }),
        listen<SensorState>("veloway:sensors", (e) => {
          handler({ type: "sensors", data: e.payload });
        }),
        listen<void>("veloway:routesChanged", () => {
          handler({ type: "routesChanged" });
        }),
        listen<DownloadProgress>("veloway:downloadProgress", (e) => {
          handler({ type: "downloadProgress", data: e.payload });
        }),
      ];

      if (onUpdateProgress) {
        registrations.push(
          listen<UpdateProgress>("veloway://update-progress", (e) => {
            onUpdateProgress(e.payload);
          })
        );
      }

      const results = await Promise.allSettled(registrations);
      const fns: UnlistenFn[] = [];
      for (const result of results) {
        if (result.status === "fulfilled") {
          fns.push(result.value);
        }
      }

      if (!active) {
        fns.forEach((fn) => fn());
        return;
      }
      unlisteners.push(...fns);
    };

    void register();

    return () => {
      active = false;
      unlisteners.forEach((fn) => fn());
    };
  }

  let closed = false;
  let socket: WebSocket | null = null;
  let retryTimer: number | null = null;
  let attempt = 0;
  let hasConnectedOnce = false;

  const connect = () => {
    if (closed || typeof window === "undefined") {
      return;
    }

    const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
    const wsUrl = `${protocol}//${window.location.host}/ws`;

    try {
      socket = new WebSocket(wsUrl);
    } catch {
      scheduleReconnect();
      return;
    }

    socket.onopen = () => {
      const isReconnect = hasConnectedOnce;
      hasConnectedOnce = true;
      attempt = 0;
      if (isReconnect) {
        onReconnect?.();
      }
    };

    socket.onmessage = (msg) => {
      try {
        const parsed = JSON.parse(String(msg.data)) as LiveEvent;
        if (parsed && typeof parsed.type === "string") {
          handler(parsed);
        }
      } catch {
        return;
      }
    };

    socket.onclose = () => {
      socket = null;
      if (!closed) {
        scheduleReconnect();
      }
    };

    socket.onerror = () => {
      socket?.close();
    };
  };

  const scheduleReconnect = () => {
    if (closed) {
      return;
    }
    const delayMs = Math.min(5000, 600 * Math.pow(1.6, attempt));
    attempt += 1;
    retryTimer = window.setTimeout(connect, delayMs);
  };

  connect();

  return () => {
    closed = true;
    if (retryTimer !== null) {
      window.clearTimeout(retryTimer);
    }
    if (socket) {
      socket.onclose = null;
      socket.close();
    }
  };
}
