import { useCallback, useEffect, useRef, useState } from "react";
import { subscribeLiveEvents, velowayApi } from "./api/client";
import { CatalogDialog } from "./components/CatalogDialog";
import { CloseIcon } from "./components/Icons";
import { SensorDialog } from "./components/SensorDialog";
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
  SystemCapabilities,
  UpdateCheckResult,
  UpdateProgress,
  UserProfile,
  WorkoutPreset,
} from "./types";
import { playFinishChime } from "./utils/audio";
import { extractErrorMessage } from "./utils/errors";

type Screen = "home" | "ride" | "summary";

const DEFAULT_PROFILE: UserProfile = {
  riderName: "Cycliste",
  weightKg: 74,
  bikeWeightKg: 8.5,
  maxHr: 185,
  restingHr: 55,
  ftpWatts: 200,
  autoPause: true,
  slopeIntensityPct: 100,
  googleStreetViewApiKey: "",
  streetViewProvider: "panoramax",
  useSimulator: false,
  routesDir: "",
  weeklyGoalKm: 80,
  remoteDebugEnabled: false,
  remoteDebugUrl: "https://veloway.homylab.dev/v1/telemetry",
  remoteDebugToken: "",
};

const DEFAULT_SENSORS: SensorState = {
  trainerConnected: false,
  trainerName: null,
  hrConnected: false,
  hrName: null,
  scanning: false,
  simulatorActive: false,
  lastError: null,
  livePowerW: 0,
  liveCadenceRpm: 0,
  liveHrBpm: null,
  lastTrainerCommand: null,
  discoveredDevices: [],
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
  power3sW: 0,
  wattsPerKg: 0,
  cadenceRpm: 0,
  heartRateBpm: null,
  hrZone: null,
  gradePct: 0,
  sentGradePct: 0,
  upcomingGradePct: 0,
  etaSec: null,
  kilojoules: 0,
  autoPaused: false,
  pausedSec: 0,
  currentPauseSec: 0,
  pauseCount: 0,
  altitudeM: 0,
  elevationGainSoFarM: 0,
  vamMph: null,
  remainingElevationGainM: 0,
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
  workout: null,
};

function normalizeProfile(loaded: UserProfile): UserProfile {
  return {
    ...DEFAULT_PROFILE,
    ...loaded,
    ftpWatts: loaded.ftpWatts ?? DEFAULT_PROFILE.ftpWatts,
    autoPause: loaded.autoPause ?? DEFAULT_PROFILE.autoPause,
    weeklyGoalKm: loaded.weeklyGoalKm ?? DEFAULT_PROFILE.weeklyGoalKm,
    remoteDebugEnabled:
      loaded.remoteDebugEnabled ?? DEFAULT_PROFILE.remoteDebugEnabled,
    remoteDebugUrl:
      loaded.remoteDebugUrl && loaded.remoteDebugUrl.trim().length > 0
        ? loaded.remoteDebugUrl
        : DEFAULT_PROFILE.remoteDebugUrl,
    remoteDebugToken:
      loaded.remoteDebugToken ?? DEFAULT_PROFILE.remoteDebugToken,
  };
}

export function App() {
  const [screen, setScreen] = useState<Screen>("home");
  const [profile, setProfile] = useState<UserProfile>(DEFAULT_PROFILE);
  const [sensors, setSensors] = useState<SensorState>(DEFAULT_SENSORS);
  const [routes, setRoutes] = useState<RouteSummary[]>([]);
  const [history, setHistory] = useState<RideRecord[]>([]);
  const [workouts, setWorkouts] = useState<WorkoutPreset[]>([]);
  const [loading, setLoading] = useState(true);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);

  const [selectedRoute, setSelectedRoute] = useState<RouteSummary | null>(null);
  const [catalogOpen, setCatalogOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [sensorDialogOpen, setSensorDialogOpen] = useState(false);
  const [savingProfile, setSavingProfile] = useState(false);
  const [startingRide, setStartingRide] = useState(false);
  const [preparingVideoRouteId, setPreparingVideoRouteId] = useState<
    string | null
  >(null);
  const [startRideError, setStartRideError] = useState<string | null>(null);
  const [finishingRide, setFinishingRide] = useState(false);

  const [activeRoute, setActiveRoute] = useState<RouteDetail | null>(null);
  const [telemetry, setTelemetry] = useState<RideTelemetry>(DEFAULT_TELEMETRY);
  const [rideSlopeIntensity, setRideSlopeIntensity] = useState(100);
  const [summaryRecord, setSummaryRecord] = useState<RideRecord | null>(null);
  const [downloads, setDownloads] = useState<Record<string, DownloadProgress>>(
    {}
  );
  const [ffmpegAvailable, setFfmpegAvailable] = useState(false);
  const [appVersion, setAppVersion] = useState("1.0.0");
  const [updaterSupported, setUpdaterSupported] = useState(false);
  const [availableUpdate, setAvailableUpdate] =
    useState<UpdateCheckResult | null>(null);
  const [updateDismissed, setUpdateDismissed] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateStatusMsg, setUpdateStatusMsg] = useState<string | null>(null);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgress | null>(
    null
  );

  const screenRef = useRef<Screen>(screen);
  screenRef.current = screen;
  const selectedRouteRef = useRef<RouteSummary | null>(selectedRoute);
  selectedRouteRef.current = selectedRoute;
  const autoFinishTriggeredRef = useRef<boolean>(false);
  const finishingRideRef = useRef<boolean>(false);
  const startAttemptRef = useRef<number>(0);
  const activeStartAttemptRef = useRef<{ id: number; routeId: string } | null>(
    null
  );
  const cancelledAttemptsRef = useRef<Set<number>>(new Set());
  const cancelledRoutesAtRef = useRef<Map<string, number>>(new Map());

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
        const [
          loadedProfile,
          loadedSensors,
          loadedRoutes,
          loadedHistory,
          loadedWorkouts,
          loadedCapabilities,
        ] = await Promise.all([
          velowayApi.getProfile(),
          velowayApi.getSensorState(),
          velowayApi.listRoutes(),
          velowayApi.listHistory(),
          velowayApi.listWorkouts().catch(() => [] as WorkoutPreset[]),
          velowayApi
            .getSystemCapabilities()
            .catch((): SystemCapabilities => ({ ffmpegAvailable: false })),
        ]);

        if (cancelled) {
          return;
        }

        const normalizedProfile = normalizeProfile(loadedProfile);
        setProfile(normalizedProfile);
        setRideSlopeIntensity(normalizedProfile.slopeIntensityPct);
        setSensors(loadedSensors);
        setRoutes(loadedRoutes);
        setHistory(loadedHistory);
        setWorkouts(loadedWorkouts);
        setFfmpegAvailable(Boolean(loadedCapabilities.ffmpegAvailable));
        if (loadedCapabilities.appVersion) {
          setAppVersion(loadedCapabilities.appVersion);
        }
        const canAutoUpdate = Boolean(loadedCapabilities.updaterSupported);
        setUpdaterSupported(canAutoUpdate);
        if (canAutoUpdate) {
          void velowayApi
            .checkForUpdate()
            .then((res) => {
              if (!cancelled && res.available) {
                setAvailableUpdate(res);
              }
            })
            .catch(() => undefined);
        }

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
            extractErrorMessage(err, "Impossible de joindre le moteur Veloway.")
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
    if (finishingRideRef.current || autoFinishTriggeredRef.current) {
      return;
    }
    autoFinishTriggeredRef.current = true;
    finishingRideRef.current = true;
    setFinishingRide(true);
    try {
      const record = await velowayApi.finishRide();
      playFinishChime();
      setSummaryRecord(record);
      setScreen("summary");
      await refreshRoutesAndHistory();
    } catch (err: unknown) {
      autoFinishTriggeredRef.current = false;
      setErrorBanner(
        extractErrorMessage(
          err,
          "Impossible d'enregistrer la fin de la sortie."
        )
      );
    } finally {
      finishingRideRef.current = false;
      setFinishingRide(false);
    }
  }, [refreshRoutesAndHistory]);

  useEffect(() => {
    const unsubscribe = subscribeLiveEvents(
      (event) => {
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
            void velowayApi
              .listRoutes()
              .then((nextRoutes) => {
                setRoutes(nextRoutes);
                setSelectedRoute((prev) =>
                  prev
                    ? (nextRoutes.find((r) => r.id === prev.id) ?? prev)
                    : null
                );
              })
              .catch(() => undefined);
            break;
          }
          case "downloadProgress": {
            const catalogId = event.data.catalogId;
            const hasActiveStart =
              activeStartAttemptRef.current?.routeId === catalogId;
            const cancelledAt = cancelledRoutesAtRef.current.get(catalogId);
            if (cancelledAt !== undefined) {
              if (Date.now() - cancelledAt >= 10_000) {
                cancelledRoutesAtRef.current.delete(catalogId);
              } else if (
                !hasActiveStart &&
                event.data.status !== "ready" &&
                event.data.status !== "cancelled"
              ) {
                break;
              }
            }
            if (hasActiveStart && event.data.status === "error") {
              break;
            }
            if (
              event.data.status === "cancelled" ||
              event.data.status === "ready"
            ) {
              setDownloads((prev) => {
                if (!(catalogId in prev)) {
                  return prev;
                }
                const next = { ...prev };
                delete next[catalogId];
                return next;
              });
            } else {
              setDownloads((prev) => ({
                ...prev,
                [catalogId]: event.data,
              }));
            }
            if (event.data.status === "ready") {
              void velowayApi
                .listRoutes()
                .then((nextRoutes) => {
                  setRoutes(nextRoutes);
                  setSelectedRoute((prev) =>
                    prev
                      ? (nextRoutes.find((r) => r.id === prev.id) ?? prev)
                      : null
                  );
                })
                .catch(() => undefined);
            }
            break;
          }
        }
      },
      (progress) => {
        setUpdateProgress(progress);
      },
      () => {
        void velowayApi.getSensorState().then(setSensors).catch(() => undefined);
        void velowayApi.getTelemetry().then(setTelemetry).catch(() => undefined);
        void velowayApi
          .listRoutes()
          .then((nextRoutes) => {
            setRoutes(nextRoutes);
            setSelectedRoute((prev) =>
              prev
                ? (nextRoutes.find((r) => r.id === prev.id) ?? prev)
                : null
            );
          })
          .catch(() => undefined);
        const activeRouteId = activeStartAttemptRef.current?.routeId ?? null;
        setDownloads((prev) => {
          const keys = Object.keys(prev);
          if (keys.length === 0) {
            return prev;
          }
          const activeEntry = activeRouteId ? prev[activeRouteId] : undefined;
          if (activeRouteId && activeEntry) {
            if (keys.length === 1) {
              return prev;
            }
            return { [activeRouteId]: activeEntry };
          }
          return {};
        });
      }
    );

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
        extractErrorMessage(
          err,
          "Impossible de lancer la recherche Bluetooth."
        )
      );
      throw err;
    }
  };

  const handleTestResistance = async (): Promise<SensorState> => {
    const next = await velowayApi.testTrainerResistance();
    setSensors(next);
    return next;
  };

  const handleToggleSimulatorFromModal = async (enabled: boolean) => {
    await handleSaveProfile({
      ...profile,
      useSimulator: enabled,
    });
  };

  const handleDeleteHistory = async (id: string) => {
    try {
      const updated = await velowayApi.deleteHistoryEntry(id);
      setHistory(updated);
      await velowayApi.listRoutes().then(setRoutes).catch(() => undefined);
    } catch (err: unknown) {
      setErrorBanner(
        extractErrorMessage(err, "Impossible de supprimer cette sortie.")
      );
    }
  };

  const handleSaveProfile = async (nextProfile: UserProfile) => {
    setSavingProfile(true);
    try {
      const saved = normalizeProfile(await velowayApi.saveProfile(nextProfile));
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
        extractErrorMessage(err, "Impossible de modifier les favoris.")
      );
    }
  };

  const handleCancelStart = (route: RouteSummary) => {
    const activeAttempt = activeStartAttemptRef.current;
    if (activeAttempt && activeAttempt.routeId === route.id) {
      cancelledAttemptsRef.current.add(activeAttempt.id);
      activeStartAttemptRef.current = null;
    }
    cancelledRoutesAtRef.current.set(route.id, Date.now());
    void velowayApi.cancelRouteVideo(route.id).catch(() => undefined);
    setDownloads((prev) => {
      if (!(route.id in prev)) {
        return prev;
      }
      const next = { ...prev };
      delete next[route.id];
      return next;
    });
    setStartRideError(null);
    setPreparingVideoRouteId((prev) => (prev === route.id ? null : prev));
    setStartingRide(false);
  };

  const handleStartRide = async (
    route: RouteSummary,
    ghost: GhostConfig,
    slopeIntensityPct: number,
    options: { startDistanceM: number; workoutId: string | null }
  ) => {
    if (installingUpdate) {
      setStartRideError(
        "Une mise à jour est en cours d'installation. Patientez jusqu'au redémarrage."
      );
      return;
    }
    const attemptId = startAttemptRef.current + 1;
    startAttemptRef.current = attemptId;
    activeStartAttemptRef.current = { id: attemptId, routeId: route.id };
    cancelledRoutesAtRef.current.delete(route.id);
    const isCurrentAttempt = () =>
      startAttemptRef.current === attemptId &&
      !cancelledAttemptsRef.current.has(attemptId);
    setStartingRide(true);
    setStartRideError(null);
    setErrorBanner(null);
    autoFinishTriggeredRef.current = false;
    try {
      if (route.visualMode === "video" && !route.videoOptimized60fps) {
        setPreparingVideoRouteId(route.id);
        setDownloads((prev) => {
          const existing = prev[route.id];
          if (
            existing &&
            (existing.status === "downloading" ||
              existing.status === "extracting")
          ) {
            return prev;
          }
          return {
            ...prev,
            [route.id]: {
              catalogId: route.id,
              status: "downloading",
              progressPct: 0,
              message: "Préparation de la vidéo locale…",
            },
          };
        });
        try {
          const updated = await velowayApi.cacheRouteVideo(route.id);
          if (!isCurrentAttempt()) {
            return;
          }
          setRoutes((prev) =>
            prev.map((item) => (item.id === updated.id ? updated : item))
          );
          setSelectedRoute((prev) =>
            prev && prev.id === updated.id ? updated : prev
          );
          setDownloads((prev) => {
            if (!(route.id in prev)) {
              return prev;
            }
            const next = { ...prev };
            delete next[route.id];
            return next;
          });
        } catch (err: unknown) {
          if (!isCurrentAttempt()) {
            return;
          }
          setDownloads((prev) => {
            if (!(route.id in prev)) {
              return prev;
            }
            const next = { ...prev };
            delete next[route.id];
            return next;
          });
          if (!route.videoCachedLocal) {
            throw err;
          }
        } finally {
          if (isCurrentAttempt()) {
            setPreparingVideoRouteId(null);
          }
        }
      }

      if (!isCurrentAttempt()) {
        return;
      }

      const detail = await velowayApi.getRoute(route.id);
      if (!isCurrentAttempt()) {
        return;
      }
      if (!options.workoutId) {
        await velowayApi.setSlopeIntensity(slopeIntensityPct);
        if (!isCurrentAttempt()) {
          return;
        }
      }
      const initialTelemetry = await velowayApi.startRide(
        route.id,
        ghost,
        options
      );
      if (!isCurrentAttempt()) {
        return;
      }
      if (!options.workoutId) {
        setProfile((prev) => ({ ...prev, slopeIntensityPct }));
      }
      setActiveRoute(detail);
      setRideSlopeIntensity(slopeIntensityPct);
      setTelemetry(initialTelemetry);
      setSelectedRoute(null);
      setStartRideError(null);
      setScreen("ride");
    } catch (err: unknown) {
      if (!isCurrentAttempt()) {
        return;
      }
      const message = extractErrorMessage(
        err,
        "Impossible de démarrer la sortie."
      );
      setStartRideError(message);
      if (selectedRouteRef.current?.id !== route.id) {
        setErrorBanner(message);
      }
    } finally {
      const wasCurrent = isCurrentAttempt();
      cancelledAttemptsRef.current.delete(attemptId);
      if (activeStartAttemptRef.current?.id === attemptId) {
        activeStartAttemptRef.current = null;
      }
      if (wasCurrent) {
        setStartingRide(false);
      }
    }
  };

  const handlePauseRide = async () => {
    try {
      const next = await velowayApi.pauseRide();
      setTelemetry(next);
    } catch (err: unknown) {
      setErrorBanner(
        extractErrorMessage(err, "Impossible de mettre la sortie en pause.")
      );
    }
  };

  const handleResumeRide = async () => {
    try {
      const next = await velowayApi.resumeRide();
      setTelemetry(next);
    } catch (err: unknown) {
      setErrorBanner(
        extractErrorMessage(err, "Impossible de reprendre la sortie.")
      );
    }
  };

  const handleChangeSlopeIntensity = async (pct: number) => {
    setRideSlopeIntensity(pct);
    try {
      await velowayApi.setSlopeIntensity(pct);
      setProfile((prev) => ({ ...prev, slopeIntensityPct: pct }));
    } catch (err: unknown) {
      setErrorBanner(
        extractErrorMessage(
          err,
          "Impossible de régler l'intensité des côtes."
        )
      );
    }
  };

  const handleSetWorkoutBias = async (biasPct: number) => {
    try {
      const next = await velowayApi.setWorkoutBias(biasPct);
      setTelemetry(next);
    } catch (err: unknown) {
      setErrorBanner(
        extractErrorMessage(
          err,
          "Impossible d'ajuster la puissance cible ERG."
        )
      );
    }
  };

  const handleSkipWorkoutBlock = async () => {
    try {
      const next = await velowayApi.skipWorkoutBlock();
      setTelemetry(next);
    } catch (err: unknown) {
      setErrorBanner(
        extractErrorMessage(err, "Impossible de passer au bloc suivant.")
      );
    }
  };

  const handleExportRide = async (rideId: string, format: "gpx" | "tcx") => {
    const exported = await velowayApi.exportRide(rideId, format);
    const blob = new Blob([exported.content], { type: exported.mimeType });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = exported.filename;
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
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

  const handleClearDownload = (catalogId: string) => {
    setDownloads((prev) => {
      if (!(catalogId in prev)) {
        return prev;
      }
      const next = { ...prev };
      delete next[catalogId];
      return next;
    });
  };

  const handleCatalogDownloadError = (catalogId: string, message: string) => {
    setDownloads((prev) => ({
      ...prev,
      [catalogId]: {
        catalogId,
        status: "error",
        progressPct: 0,
        message,
      },
    }));
  };

  const handleDeleteRoute = async (route: RouteSummary) => {
    await velowayApi.deleteRoute(route.id);
    cancelledRoutesAtRef.current.delete(route.id);
    setDownloads((prev) => {
      if (!(route.id in prev)) {
        return prev;
      }
      const next = { ...prev };
      delete next[route.id];
      return next;
    });
    setRoutes((prev) => prev.filter((item) => item.id !== route.id));
    await velowayApi.listRoutes().then(setRoutes).catch(() => undefined);
  };

  const handleWorkoutImported = (created: WorkoutPreset) => {
    setWorkouts((prev) => {
      const exists = prev.some((item) => item.id === created.id);
      return exists
        ? prev.map((item) => (item.id === created.id ? created : item))
        : [...prev, created];
    });
    void velowayApi
      .listWorkouts()
      .then(setWorkouts)
      .catch(() => undefined);
  };

  const handleSelectHistory = (record: RideRecord) => {
    setSummaryRecord(record);
    setScreen("summary");
  };

  const handleCheckForUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateStatusMsg(null);
    try {
      const res = await velowayApi.checkForUpdate();
      if (res.currentVersion) {
        setAppVersion(res.currentVersion);
      }
      if (res.available && res.latestVersion) {
        setAvailableUpdate(res);
        setUpdateDismissed(false);
        setUpdateStatusMsg(`Nouvelle version v${res.latestVersion} disponible`);
      } else {
        setAvailableUpdate(null);
        setUpdateStatusMsg(
          `Veloway est à jour (v${res.currentVersion || appVersion})`
        );
      }
    } catch (err: unknown) {
      setUpdateStatusMsg(
        extractErrorMessage(
          err,
          "Impossible de vérifier les mises à jour pour le moment."
        )
      );
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleInstallUpdate = async () => {
    if (installingUpdate) {
      return;
    }
    setUpdateDismissed(false);
    setInstallingUpdate(true);
    setUpdateProgress(null);
    setUpdateStatusMsg(null);
    try {
      await velowayApi.installUpdate();
    } catch (err: unknown) {
      const message = extractErrorMessage(
        err,
        "Impossible d'installer la mise à jour."
      );
      setUpdateStatusMsg(message);
      setErrorBanner(message);
      setInstallingUpdate(false);
    }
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
          downloads={downloads}
          riderName={profile.riderName}
          weeklyGoalKm={profile.weeklyGoalKm}
          loading={loading}
          availableUpdate={availableUpdate}
          updateDismissed={updateDismissed}
          installingUpdate={installingUpdate}
          updateProgress={updateProgress}
          onInstallUpdate={() => void handleInstallUpdate()}
          onDismissUpdate={() => setUpdateDismissed(true)}
          onOpenSensors={() => setSensorDialogOpen(true)}
          onOpenCatalog={() => setCatalogOpen(true)}
          onOpenSettings={() => setSettingsOpen(true)}
          onSelectRoute={(route) => {
            setStartRideError(null);
            setSelectedRoute(route);
          }}
          onToggleFavorite={(route) => void handleToggleFavorite(route)}
          onSelectHistory={handleSelectHistory}
          onDeleteHistory={handleDeleteHistory}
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
          onSetWorkoutBias={(biasPct) => void handleSetWorkoutBias(biasPct)}
          onSkipWorkoutBlock={() => void handleSkipWorkoutBlock()}
          onFinish={() => void handleFinishRide()}
          onSimulatorInput={handleSimulatorInput}
        />
      )}

      {screen === "summary" && summaryRecord && (
        <SummaryScreen
          record={summaryRecord}
          routeProfilePoints={summaryRouteProfile}
          onExportRide={handleExportRide}
          onBackHome={() => {
            setSummaryRecord(null);
            setActiveRoute(null);
            setScreen("home");
          }}
        />
      )}

      <StartRideDialog
        route={selectedRoute}
        sensors={sensors}
        defaultSlopeIntensityPct={profile.slopeIntensityPct}
        workouts={workouts}
        ftpWatts={profile.ftpWatts}
        starting={startingRide}
        preparingVideo={
          selectedRoute !== null && preparingVideoRouteId === selectedRoute.id
        }
        startError={startRideError}
        installingUpdate={installingUpdate}
        ffmpegAvailable={ffmpegAvailable}
        cachingProgress={
          selectedRoute ? (downloads[selectedRoute.id] ?? null) : null
        }
        onClose={() => {
          if (startingRide) {
            return;
          }
          setStartRideError(null);
          setSelectedRoute(null);
        }}
        onCancelStart={handleCancelStart}
        onStart={(route, ghost, pct, options) =>
          void handleStartRide(route, ghost, pct, options)
        }
        onDeleteRoute={handleDeleteRoute}
      />

      <CatalogDialog
        open={catalogOpen}
        downloads={downloads}
        onClose={() => setCatalogOpen(false)}
        onRouteAdded={handleRouteAdded}
        onWorkoutImported={handleWorkoutImported}
        onDownloadError={handleCatalogDownloadError}
        onClearDownload={handleClearDownload}
      />

      <SettingsDialog
        open={settingsOpen}
        profile={profile}
        saving={savingProfile}
        appVersion={appVersion}
        updaterSupported={updaterSupported}
        availableUpdate={availableUpdate}
        checkingUpdate={checkingUpdate}
        updateStatusMsg={updateStatusMsg}
        installingUpdate={installingUpdate}
        updateProgress={updateProgress}
        onCheckForUpdate={() => void handleCheckForUpdate()}
        onInstallUpdate={() => void handleInstallUpdate()}
        onClose={() => {
          if (!installingUpdate) {
            setSettingsOpen(false);
          }
        }}
        onSave={handleSaveProfile}
      />

      <SensorDialog
        open={sensorDialogOpen}
        sensors={sensors}
        profile={profile}
        onClose={() => setSensorDialogOpen(false)}
        onScan={handleScanSensors}
        onTestResistance={handleTestResistance}
        onToggleSimulator={handleToggleSimulatorFromModal}
        onSensorsChange={setSensors}
      />
    </>
  );
}
