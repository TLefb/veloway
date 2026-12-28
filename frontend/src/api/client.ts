import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  CatalogEntry,
  DownloadProgress,
  GhostConfig,
  LiveEvent,
  RideRecord,
  RideTelemetry,
  RouteDetail,
  RouteSummary,
  SensorState,
  SimulatorInput,
  UserProfile,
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
    url.startsWith("youtube://") ||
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

  startRide(routeId: string, ghost: GhostConfig): Promise<RideTelemetry> {
    if (isTauriRuntime()) {
      return invoke<RideTelemetry>("start_ride", { routeId, ghost });
    }
    return httpJson<RideTelemetry>("/api/ride/start", {
      method: "POST",
      body: JSON.stringify({ routeId, ghost }),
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
  handler: (event: LiveEvent) => void
): () => void {
  if (isTauriRuntime()) {
    let active = true;
    const unlisteners: UnlistenFn[] = [];

    const register = async () => {
      const fns = await Promise.all([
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
      ]);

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
      attempt = 0;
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
