import { useCallback, useEffect, useRef, useState } from "react";
import { subscribeLiveEvents, velowayApi } from "./api/client";
import { CatalogDialog } from "./components/CatalogDialog";
import { CloseIcon } from "./components/Icons";
import { SettingsDialog } from "./components/SettingsDialog";
import { StartRideDialog } from "./components/StartRideDialog";
import { HomeScreen } from "./screens/HomeScreen";
import { RideScreen } from "./screens/RideScreen";
import { SummaryScreen } from "./screens/SummaryScreen";
import type {
  DownloadProgress,
  GhostConfig,
  RideRecord,
  RideTelemetry,
  RouteDetail,
  RouteSummary,
  SensorState,
  SimulatorInput,
  UserProfile,
} from "./types";

type Screen = "home" | "ride" | "summary";

const DEFAULT_PROFILE: UserProfile = {
  riderName: "Cycliste",
  weightKg: 74,
  bikeWeightKg: 8.5,
  maxHr: 185,
  restingHr: 55,
  slopeIntensityPct: 100,
  googleStreetViewApiKey: "",
  streetViewProvider: "panoramax",
  useSimulator: false,
  routesDir: "",
};

const DEFAULT_SENSORS: SensorState = {
  trainerConnected: false,
  trainerName: null,
  hrConnected: false,
  hrName: null,
  scanning: false,
  simulatorActive: false,
  lastError: null,
};

const DEFAULT_TELEMETRY: RideTelemetry = {
  state: "idle",
  routeId: null,
  elapsedSec: 0,
  distanceM: 0,
  remainingM: 0,
  progressPct: 0,
  speedKmh: 0,
  powerW: 0,
  cadenceRpm: 0,
  heartRateBpm: null,
  hrZone: null,
  gradePct: 0,
  sentGradePct: 0,
  altitudeM: 0,
  elevationGainSoFarM: 0,
  lat: 0,
  lon: 0,
  bearingDeg: 0,
  videoTargetSec: null,
  videoPlaybackRate: 1,
  currentPanoUrl: null,
  nextPanoUrls: [],
  ghostDistanceM: null,
  ghostDeltaSec: null,
  avgSpeedKmh: 0,
  avgPowerW: 0,
  avgHrBpm: null,
  maxHrBpm: null,
};

export function App() {
  const [screen, setScreen] = useState<Screen>("home");
  const [profile, setProfile] = useState<UserProfile>(DEFAULT_PROFILE);
  const [sensors, setSensors] = useState<SensorState>(DEFAULT_SENSORS);
  const [routes, setRoutes] = useState<RouteSummary[]>([]);
  const [history, setHistory] = useState<RideRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);

  const [selectedRoute, setSelectedRoute] = useState<RouteSummary | null>(null);
  const [catalogOpen, setCatalogOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [savingProfile, setSavingProfile] = useState(false);
  const [startingRide, setStartingRide] = useState(false);
  const [finishingRide, setFinishingRide] = useState(false);

  const [activeRoute, setActiveRoute] = useState<RouteDetail | null>(null);
  const [telemetry, setTelemetry] = useState<RideTelemetry>(DEFAULT_TELEMETRY);
  const [rideSlopeIntensity, setRideSlopeIntensity] = useState(100);
  const [summaryRecord, setSummaryRecord] = useState<RideRecord | null>(null);
  const [downloads, setDownloads] = useState<Record<string, DownloadProgress>>(
    {}
  );

  const screenRef = useRef<Screen>(screen);
  screenRef.current = screen;
  const autoFinishTriggeredRef = useRef<boolean>(false);

  const refreshRoutesAndHistory = useCallback(async () => {
    const [nextRoutes, nextHistory] = await Promise.all([
      velowayApi.listRoutes(),
      velowayApi.listHistory(),
    ]);
    setRoutes(nextRoutes);
    setHistory(nextHistory);
  }, []);

  useEffect(() => {
    let cancelled = false;

    const bootstrap = async () => {
      setLoading(true);
      try {
        const [loadedProfile, loadedSensors, loadedRoutes, loadedHistory] =
          await Promise.all([
            velowayApi.getProfile(),
            velowayApi.getSensorState(),
            velowayApi.listRoutes(),
            velowayApi.listHistory(),
          ]);

        if (cancelled) {
          return;
        }

        setProfile(loadedProfile);
        setRideSlopeIntensity(loadedProfile.slopeIntensityPct);
        setSensors(loadedSensors);
        setRoutes(loadedRoutes);
        setHistory(loadedHistory);

        const currentTel = await velowayApi.getTelemetry().catch(() => null);
        if (
          !cancelled &&
          currentTel &&
          (currentTel.state === "running" || currentTel.state === "paused") &&
          currentTel.routeId
        ) {
          const detail = await velowayApi.getRoute(currentTel.routeId);
          if (!cancelled) {
            setActiveRoute(detail);
            setTelemetry(currentTel);
            setScreen("ride");
          }
        }
      } catch (err: unknown) {
        if (!cancelled) {
          setErrorBanner(
            err instanceof Error
              ? err.message
              : "Impossible de joindre le moteur Veloway."
          );
        }
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    };

    void bootstrap();

    return () => {
      cancelled = true;
    };
  }, []);

  const handleFinishRide = useCallback(async () => {
    if (finishingRide || autoFinishTriggeredRef.current) {
      return;
    }
    autoFinishTriggeredRef.current = true;
    setFinishingRide(true);
    try {
      const record = await velowayApi.finishRide();
      setSummaryRecord(record);
      setScreen("summary");
      await refreshRoutesAndHistory();
    } catch (err: unknown) {
      autoFinishTriggeredRef.current = false;
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible d'enregistrer la fin de la sortie."
      );
    } finally {
      setFinishingRide(false);
    }
  }, [finishingRide, refreshRoutesAndHistory]);

  useEffect(() => {
    const unsubscribe = subscribeLiveEvents((event) => {
      switch (event.type) {
        case "telemetry": {
          setTelemetry(event.data);
          if (
            event.data.state === "finished" &&
            event.data.remainingM <= 1 &&
            screenRef.current === "ride" &&
            !autoFinishTriggeredRef.current
          ) {
            void handleFinishRide();
          }
          break;
        }
        case "sensors": {
          setSensors(event.data);
          break;
        }
        case "routesChanged": {
          void velowayApi.listRoutes().then(setRoutes).catch(() => undefined);
          break;
        }
        case "downloadProgress": {
          setDownloads((prev) => ({
            ...prev,
            [event.data.catalogId]: event.data,
          }));
          if (event.data.status === "ready") {
            void velowayApi.listRoutes().then(setRoutes).catch(() => undefined);
          }
          break;
        }
      }
    });

    return unsubscribe;
  }, [handleFinishRide]);

  useEffect(() => {
    if (screen === "ride" && activeRoute) {
      document.title = `Sortie — ${activeRoute.name} | Veloway`;
    } else if (screen === "summary" && summaryRecord) {
      document.title = `Résumé — ${summaryRecord.routeName} | Veloway`;
    } else {
      document.title = "Veloway — Parcours d'entraînement";
    }
  }, [screen, activeRoute, summaryRecord]);

  const handleScanSensors = async () => {
    try {
      const next = await velowayApi.scanSensors();
      setSensors(next);
    } catch (err: unknown) {
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible de lancer la recherche Bluetooth."
      );
    }
  };

  const handleSaveProfile = async (nextProfile: UserProfile) => {
    setSavingProfile(true);
    try {
      const saved = await velowayApi.saveProfile(nextProfile);
      setProfile(saved);
      setRideSlopeIntensity(saved.slopeIntensityPct);
      const nextSensors = await velowayApi.getSensorState().catch(() => null);
      if (nextSensors) {
        setSensors(nextSensors);
      }
    } finally {
      setSavingProfile(false);
    }
  };

  const handleToggleFavorite = async (route: RouteSummary) => {
    try {
      const updated = await velowayApi.toggleFavorite(route.id);
      setRoutes((prev) =>
        prev.map((item) => (item.id === updated.id ? updated : item))
      );
    } catch (err: unknown) {
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible de modifier les favoris."
      );
    }
  };

  const handleStartRide = async (
    route: RouteSummary,
    ghost: GhostConfig,
    slopeIntensityPct: number
  ) => {
    setStartingRide(true);
    setErrorBanner(null);
    autoFinishTriggeredRef.current = false;
    try {
      const detail = await velowayApi.getRoute(route.id);
      await velowayApi.setSlopeIntensity(slopeIntensityPct);
      const initialTelemetry = await velowayApi.startRide(route.id, ghost);
      setActiveRoute(detail);
      setRideSlopeIntensity(slopeIntensityPct);
      setTelemetry(initialTelemetry);
      setSelectedRoute(null);
      setScreen("ride");
    } catch (err: unknown) {
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible de démarrer la sortie."
      );
    } finally {
      setStartingRide(false);
    }
  };

  const handlePauseRide = async () => {
    try {
      const next = await velowayApi.pauseRide();
      setTelemetry(next);
    } catch (err: unknown) {
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible de mettre la sortie en pause."
      );
    }
  };

  const handleResumeRide = async () => {
    try {
      const next = await velowayApi.resumeRide();
      setTelemetry(next);
    } catch (err: unknown) {
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible de reprendre la sortie."
      );
    }
  };

  const handleChangeSlopeIntensity = async (pct: number) => {
    setRideSlopeIntensity(pct);
    try {
      await velowayApi.setSlopeIntensity(pct);
    } catch (err: unknown) {
      setErrorBanner(
        err instanceof Error
          ? err.message
          : "Impossible de régler l'intensité des côtes."
      );
    }
  };

  const handleSimulatorInput = (input: SimulatorInput) => {
    void velowayApi.setSimulatorInput(input).catch(() => undefined);
  };

  const handleRouteAdded = (created: RouteSummary) => {
    setRoutes((prev) => {
      const exists = prev.some((r) => r.id === created.id);
      return exists
        ? prev.map((r) => (r.id === created.id ? created : r))
        : [created, ...prev];
    });
  };

  const handleSelectHistory = (record: RideRecord) => {
    setSummaryRecord(record);
    setScreen("summary");
  };

  const summaryRouteProfile = summaryRecord
    ? routes.find((r) => r.id === summaryRecord.routeId)?.profilePreview ?? []
    : [];

  return (
    <>
      {errorBanner && (
        <div role="alert" className="global-error-banner">
          <span>{errorBanner}</span>
          <button
            type="button"
            className="icon-btn"
            onClick={() => setErrorBanner(null)}
            aria-label="Fermer le message d'erreur"
          >
            <CloseIcon size={17} />
          </button>
        </div>
      )}

      {screen === "home" && (
        <HomeScreen
          routes={routes}
          history={history}
          sensors={sensors}
          riderName={profile.riderName}
          loading={loading}
          onScanSensors={() => void handleScanSensors()}
          onOpenCatalog={() => setCatalogOpen(true)}
          onOpenSettings={() => setSettingsOpen(true)}
          onSelectRoute={(route) => setSelectedRoute(route)}
          onToggleFavorite={(route) => void handleToggleFavorite(route)}
          onSelectHistory={handleSelectHistory}
        />
      )}

      {screen === "ride" && activeRoute && (
        <RideScreen
          route={activeRoute}
          telemetry={telemetry}
          sensors={sensors}
          slopeIntensityPct={rideSlopeIntensity}
          finishing={finishingRide}
          onPause={() => void handlePauseRide()}
          onResume={() => void handleResumeRide()}
          onChangeSlopeIntensity={(pct) => void handleChangeSlopeIntensity(pct)}
          onFinish={() => void handleFinishRide()}
          onSimulatorInput={handleSimulatorInput}
        />
      )}

      {screen === "summary" && summaryRecord && (
        <SummaryScreen
          record={summaryRecord}
          routeProfilePoints={summaryRouteProfile}
          onBackHome={() => {
            setSummaryRecord(null);
            setActiveRoute(null);
            setScreen("home");
          }}
        />
      )}

      <StartRideDialog
        route={selectedRoute}
        defaultSlopeIntensityPct={profile.slopeIntensityPct}
        starting={startingRide}
        onClose={() => setSelectedRoute(null)}
        onStart={(route, ghost, pct) => void handleStartRide(route, ghost, pct)}
      />

      <CatalogDialog
        open={catalogOpen}
        downloads={downloads}
        onClose={() => setCatalogOpen(false)}
        onRouteAdded={handleRouteAdded}
      />

      <SettingsDialog
        open={settingsOpen}
        profile={profile}
        saving={savingProfile}
        onClose={() => setSettingsOpen(false)}
        onSave={handleSaveProfile}
      />
    </>
  );
}
