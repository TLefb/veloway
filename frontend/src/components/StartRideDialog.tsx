import { useEffect, useId, useRef, useState } from "react";
import { useModalDialog } from "../hooks/useModalDialog";
import type {
  DownloadProgress,
  GhostConfig,
  RouteSummary,
  SensorState,
  WorkoutPreset,
} from "../types";
import { extractErrorMessage } from "../utils/errors";
import {
  formatDifficultyLabel,
  formatDistanceKm,
  formatDuration,
  formatElevation,
  formatGrade,
  formatMinutesEstimate,
  formatRouteLocation,
  formatVisualModeLabel,
} from "../utils/format";
import { ElevationProfile } from "./ElevationProfile";
import {
  CheckIcon,
  CloseIcon,
  DownloadIcon,
  PlayIcon,
  RoadIcon,
  TrophyIcon,
} from "./Icons";

interface StartRideDialogProps {
  route: RouteSummary | null;
  sensors: SensorState;
  defaultSlopeIntensityPct: number;
  workouts: WorkoutPreset[];
  ftpWatts: number;
  starting: boolean;
  startError: string | null;
  installingUpdate?: boolean;
  ffmpegAvailable: boolean;
  cachingProgress: DownloadProgress | null;
  onClose: () => void;
  onStart: (
    route: RouteSummary,
    ghost: GhostConfig,
    slopeIntensityPct: number,
    options: { startDistanceM: number; workoutId: string | null }
  ) => void;
  onCacheRouteVideo?: (route: RouteSummary) => Promise<void>;
  onDeleteRoute?: (route: RouteSummary) => Promise<void>;
}

type GhostMode = "none" | "personalBest" | "pacer";
type RideMode = "free" | "erg";

const SLOPE_PRESETS = [50, 75, 100] as const;

function getWorkoutZoneColor(ftpPct: number): string {
  if (ftpPct >= 105) {
    return "#D9423E";
  }
  if (ftpPct >= 90) {
    return "#E57A2E";
  }
  if (ftpPct >= 76) {
    return "#E8B923";
  }
  if (ftpPct >= 60) {
    return "#4DA37A";
  }
  return "#7A8B99";
}

function getWorkoutWattRangeLabel(
  workout: WorkoutPreset,
  ftpWatts: number
): string {
  if (workout.blocks.length === 0) {
    return `${Math.round(ftpWatts)} W`;
  }
  const watts = workout.blocks.map((block) =>
    Math.max(50, Math.round((block.targetFtpPct / 100) * ftpWatts))
  );
  const minW = Math.min(...watts);
  const maxW = Math.max(...watts);
  return minW === maxW ? `${minW} W` : `${minW}–${maxW} W`;
}

export function StartRideDialog({
  route,
  sensors,
  defaultSlopeIntensityPct,
  workouts,
  ftpWatts,
  starting,
  startError,
  installingUpdate = false,
  cachingProgress,
  onClose,
  onStart,
  onCacheRouteVideo,
  onDeleteRoute,
}: StartRideDialogProps) {
  const open = route !== null;
  const { dialogRef, dialogProps } = useModalDialog({
    open,
    onClose,
    preventClose: starting,
  });
  const titleId = useId();
  const wattsId = useId();
  const startKmId = useId();

  const [ghostMode, setGhostMode] = useState<GhostMode>("none");
  const [pacerWatts, setPacerWatts] = useState<number>(190);
  const [slopeIntensityPct, setSlopeIntensityPct] = useState<number>(
    defaultSlopeIntensityPct
  );
  const [startDistanceM, setStartDistanceM] = useState<number>(0);
  const [rideMode, setRideMode] = useState<RideMode>("free");
  const [selectedWorkoutId, setSelectedWorkoutId] = useState<string | null>(
    null
  );
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [cachingLocal, setCachingLocal] = useState(false);
  const [cacheError, setCacheError] = useState<string | null>(null);

  const routeId = route?.id ?? null;
  const initInputsRef = useRef({ route, defaultSlopeIntensityPct, workouts });
  initInputsRef.current = { route, defaultSlopeIntensityPct, workouts };

  useEffect(() => {
    const {
      route: currentRoute,
      defaultSlopeIntensityPct: initialSlopePct,
      workouts: currentWorkouts,
    } = initInputsRef.current;
    if (!routeId || !currentRoute) {
      return;
    }
    const routeMaxStartM = Math.max(
      0,
      Math.floor((currentRoute.distanceM - 500) / 100) * 100
    );
    const initialResumeM =
      currentRoute.resumeDistanceM !== null &&
      currentRoute.resumeDistanceM >= 300 &&
      routeMaxStartM > 0
        ? Math.min(
            routeMaxStartM,
            Math.round(currentRoute.resumeDistanceM / 100) * 100
          )
        : 0;
    setGhostMode(currentRoute.bestTimeSec !== null ? "personalBest" : "none");
    setSlopeIntensityPct(initialSlopePct);
    setStartDistanceM(initialResumeM);
    setRideMode("free");
    setSelectedWorkoutId(currentWorkouts[0]?.id ?? null);
    setConfirmDelete(false);
    setDeleting(false);
    setDeleteError(null);
    setCachingLocal(false);
    setCacheError(null);
  }, [routeId]);

  const safeFtp = ftpWatts > 0 ? ftpWatts : 200;
  const maxStartM = route
    ? Math.max(0, Math.floor((route.distanceM - 500) / 100) * 100)
    : 0;
  const resumeDistanceM = route?.resumeDistanceM ?? null;
  const hasResume =
    resumeDistanceM !== null && resumeDistanceM >= 300 && maxStartM > 0;
  const resumeTargetM = hasResume
    ? Math.min(maxStartM, Math.round(resumeDistanceM / 100) * 100)
    : 0;

  const handleConfirm = () => {
    if (!route) {
      return;
    }
    let ghost: GhostConfig;
    if (ghostMode === "personalBest" && route.bestTimeSec !== null) {
      ghost = { mode: "personalBest" };
    } else if (ghostMode === "pacer") {
      ghost = { mode: "pacer", targetWatts: pacerWatts };
    } else {
      ghost = { mode: "none" };
    }
    const workoutId =
      rideMode === "erg" ? selectedWorkoutId ?? workouts[0]?.id ?? null : null;
    onStart(route, ghost, slopeIntensityPct, {
      startDistanceM,
      workoutId,
    });
  };

  const isCacheableVideoRoute = Boolean(route && route.visualMode === "video");
  const isCachingBusy =
    cachingLocal ||
    cachingProgress?.status === "downloading" ||
    cachingProgress?.status === "extracting";

  const handleCacheVideo = async () => {
    if (!route || !onCacheRouteVideo || isCachingBusy) {
      return;
    }
    setCachingLocal(true);
    setCacheError(null);
    try {
      await onCacheRouteVideo(route);
    } catch (err: unknown) {
      setCacheError(
        extractErrorMessage(err, "Impossible d'enregistrer la vidéo en local.")
      );
    } finally {
      setCachingLocal(false);
    }
  };

  const handleConfirmDelete = async () => {
    if (!route || !onDeleteRoute || deleting || isCachingBusy) {
      return;
    }
    setDeleting(true);
    setDeleteError(null);
    try {
      await onDeleteRoute(route);
      setConfirmDelete(false);
      onClose();
    } catch (err: unknown) {
      setDeleteError(
        extractErrorMessage(err, "Impossible de retirer ce parcours.")
      );
    } finally {
      setDeleting(false);
    }
  };

  return (
    <dialog
      ref={dialogRef}
      className="modal-dialog modal-dialog--start"
      aria-labelledby={titleId}
      {...dialogProps}
    >
      {route && (
        <div className="modal-shell">
          <div className="modal-header">
            <div>
              <h1 id={titleId} className="modal-title">
                {route.name}
              </h1>
              <p className="modal-subtitle">
                {formatRouteLocation(route.region, route.country)}
              </p>
            </div>
            <button
              type="button"
              className="icon-btn"
              onClick={onClose}
              disabled={starting || deleting}
              aria-label="Fermer la fenêtre"
            >
              <CloseIcon size={20} />
            </button>
          </div>

          <div className="modal-body modal-body--scroll">
            <div className="start-profile-box">
              <ElevationProfile
                variant="card"
                points={route.profilePreview}
                totalDistanceM={route.distanceM}
                currentDistanceM={startDistanceM}
              />
            </div>

            {maxStartM > 0 && (
              <fieldset className="option-group">
                <legend className="option-legend">Point de départ</legend>
                <div className="slider-field">
                  <div className="slider-field-header">
                    <label htmlFor={startKmId} className="tabular">
                      Départ : km {formatDistanceKm(startDistanceM, 1)} — Restant{" "}
                      {formatDistanceKm(
                        Math.max(0, route.distanceM - startDistanceM),
                        1
                      )}{" "}
                      km
                    </label>
                  </div>
                  <input
                    id={startKmId}
                    type="range"
                    min={0}
                    max={maxStartM}
                    step={100}
                    value={startDistanceM}
                    onChange={(e) => setStartDistanceM(Number(e.target.value))}
                  />
                  {(hasResume || startDistanceM > 0) && (
                    <div className="start-point-actions">
                      {hasResume && resumeDistanceM !== null && (
                        <button
                          type="button"
                          className="btn btn--secondary btn--compact"
                          onClick={() => setStartDistanceM(resumeTargetM)}
                        >
                          Reprendre au km {formatDistanceKm(resumeDistanceM, 1)}
                        </button>
                      )}
                      {startDistanceM > 0 && (
                        <button
                          type="button"
                          className="btn btn--ghost btn--compact"
                          onClick={() => setStartDistanceM(0)}
                        >
                          Depuis le départ
                        </button>
                      )}
                    </div>
                  )}
                </div>
              </fieldset>
            )}

            <div className="start-metrics-grid">
              <div className="metric-cell">
                <span className="metric-label">Distance</span>
                <span className="metric-value tabular">
                  {formatDistanceKm(route.distanceM)} km
                </span>
              </div>
              <div className="metric-cell">
                <span className="metric-label">Dénivelé positif</span>
                <span className="metric-value tabular">
                  +{formatElevation(route.elevationGainM)}
                </span>
              </div>
              <div className="metric-cell">
                <span className="metric-label">Pente moy. / max</span>
                <span className="metric-value tabular">
                  {formatGrade(route.avgGradePct)} / {formatGrade(route.maxGradePct)}
                </span>
              </div>
              <div className="metric-cell">
                <span className="metric-label">Durée estimée</span>
                <span className="metric-value tabular">
                  {formatMinutesEstimate(route.estimatedMinutes)}
                </span>
              </div>
            </div>

            <div className="start-badges-row">
              <span className="tag-chip">
                {formatDifficultyLabel(route.difficulty)}
              </span>
              <span className="tag-chip">
                <RoadIcon size={14} />
                {formatVisualModeLabel(route.visualMode)}
              </span>
              {route.bestTimeSec !== null && (
                <span className="tag-chip tag-chip--gold">
                  <TrophyIcon size={14} />
                  Record {formatDuration(route.bestTimeSec)}
                </span>
              )}
            </div>

            {isCacheableVideoRoute && (
              <div className="start-video-cache-box">
                <div className="start-video-cache-row">
                  {route.videoOptimized60fps ? (
                    <span className="video-cache-tag video-cache-tag--optimal">
                      <CheckIcon size={14} />
                      <span>Vidéo locale 1080p · 60 fps ✓</span>
                    </span>
                  ) : route.videoCachedLocal ? (
                    <>
                      <span className="video-cache-tag">
                        <CheckIcon size={14} />
                        <span>Vidéo en local ✓</span>
                      </span>
                      {onCacheRouteVideo && (
                        <button
                          type="button"
                          className="btn btn--secondary btn--compact"
                          disabled={isCachingBusy || starting || deleting}
                          onClick={() => void handleCacheVideo()}
                        >
                          <DownloadIcon size={14} />
                          <span>
                            {isCachingBusy
                              ? "Téléchargement / optimisation…"
                              : "Optimiser en 1080p · 60 fps"}
                          </span>
                        </button>
                      )}
                    </>
                  ) : (
                    onCacheRouteVideo && (
                      <>
                        <span className="start-video-cache-hint">
                          Téléchargez en local (1080p · 60 fps) pour une vitesse
                          continue fluide et hors-ligne
                        </span>
                        <button
                          type="button"
                          className="btn btn--secondary btn--compact"
                          disabled={isCachingBusy || starting || deleting}
                          onClick={() => void handleCacheVideo()}
                        >
                          <DownloadIcon size={14} />
                          <span>
                            {isCachingBusy
                              ? "Téléchargement / optimisation…"
                              : "Télécharger en local"}
                          </span>
                        </button>
                      </>
                    )
                  )}
                </div>

                {isCachingBusy && (
                  <div className="start-video-cache-progress">
                    <progress
                      value={cachingProgress?.progressPct ?? 0}
                      max={100}
                      aria-label={`Optimisation locale pour ${route.name}`}
                    />
                    <span className="catalog-progress-text tabular">
                      {cachingProgress?.message ||
                        "Préparation de la vidéo locale…"}{" "}
                      {cachingProgress && cachingProgress.progressPct > 0
                        ? `(${Math.round(cachingProgress.progressPct)} %)`
                        : ""}
                    </span>
                  </div>
                )}

                {(cacheError || cachingProgress?.status === "error") && (
                  <div role="alert" className="inline-alert">
                    {cacheError || cachingProgress?.message}
                  </div>
                )}
              </div>
            )}

            <fieldset className="option-group">
              <legend className="option-legend">Mode de sortie</legend>
              <div className="segmented-grid segmented-grid--two">
                <button
                  type="button"
                  className={`choice-tile ${
                    rideMode === "free" ? "choice-tile--selected" : ""
                  }`}
                  aria-pressed={rideMode === "free"}
                  onClick={() => setRideMode("free")}
                >
                  <span className="choice-tile-title">Sortie libre</span>
                  <span className="choice-tile-hint">Pente réelle du parcours</span>
                </button>

                <button
                  type="button"
                  className={`choice-tile ${
                    rideMode === "erg" ? "choice-tile--selected" : ""
                  }`}
                  aria-pressed={rideMode === "erg"}
                  disabled={workouts.length === 0}
                  onClick={() => {
                    setRideMode("erg");
                    if (!selectedWorkoutId && workouts[0]) {
                      setSelectedWorkoutId(workouts[0].id);
                    }
                  }}
                >
                  <span className="choice-tile-title">Séance guidée</span>
                  <span className="choice-tile-hint">
                    Mode ERG · FTP {Math.round(safeFtp)} W
                  </span>
                </button>
              </div>

              {rideMode === "erg" && workouts.length > 0 && (
                <div className="workout-grid">
                  {workouts.map((workout) => {
                    const isSelected =
                      (selectedWorkoutId ?? workouts[0]?.id) === workout.id;
                    const totalSec = Math.max(
                      1,
                      workout.totalDurationSec ||
                        workout.blocks.reduce((acc, b) => acc + b.durationSec, 0)
                    );
                    const maxPct = Math.max(
                      100,
                      ...workout.blocks.map((b) => b.targetFtpPct)
                    );
                    let cursorX = 0;

                    return (
                      <button
                        key={workout.id}
                        type="button"
                        className={`workout-card ${
                          isSelected ? "workout-card--selected" : ""
                        }`}
                        aria-pressed={isSelected}
                        onClick={() => setSelectedWorkoutId(workout.id)}
                      >
                        <div className="workout-card-head">
                          <span className="workout-card-name">
                            {workout.name}
                          </span>
                          <span className="workout-card-duration tabular">
                            {formatMinutesEstimate(totalSec / 60)}
                          </span>
                        </div>
                        <svg
                          viewBox="0 0 120 28"
                          preserveAspectRatio="none"
                          aria-hidden="true"
                          className="workout-mini-svg"
                        >
                          {workout.blocks.map((block, idx) => {
                            const width = Math.max(
                              1.2,
                              (block.durationSec / totalSec) * 120
                            );
                            const barH = Math.max(
                              4,
                              (block.targetFtpPct / maxPct) * 24
                            );
                            const x = cursorX;
                            cursorX += width;
                            return (
                              <rect
                                key={idx}
                                x={x}
                                y={28 - barH}
                                width={Math.max(0.8, width - 0.8)}
                                height={barH}
                                rx={1.2}
                                fill={getWorkoutZoneColor(block.targetFtpPct)}
                              />
                            );
                          })}
                        </svg>
                        <div className="workout-card-meta tabular">
                          <span>{getWorkoutWattRangeLabel(workout, safeFtp)}</span>
                          <span className="workout-card-category">
                            {workout.category}
                          </span>
                        </div>
                      </button>
                    );
                  })}
                </div>
              )}
            </fieldset>

            <fieldset className="option-group">
              <legend className="option-legend">Fantôme</legend>
              <div className="segmented-grid segmented-grid--three">
                <button
                  type="button"
                  className={`choice-tile ${
                    ghostMode === "none" ? "choice-tile--selected" : ""
                  }`}
                  aria-pressed={ghostMode === "none"}
                  onClick={() => setGhostMode("none")}
                >
                  <span className="choice-tile-title">Aucun</span>
                  <span className="choice-tile-hint">Sortie libre</span>
                </button>

                <button
                  type="button"
                  className={`choice-tile ${
                    ghostMode === "personalBest" ? "choice-tile--selected" : ""
                  }`}
                  aria-pressed={ghostMode === "personalBest"}
                  disabled={route.bestTimeSec === null}
                  onClick={() => setGhostMode("personalBest")}
                >
                  <span className="choice-tile-title">Mon record</span>
                  <span className="choice-tile-hint tabular">
                    {route.bestTimeSec !== null
                      ? formatDuration(route.bestTimeSec)
                      : "Pas encore de temps"}
                  </span>
                </button>

                <button
                  type="button"
                  className={`choice-tile ${
                    ghostMode === "pacer" ? "choice-tile--selected" : ""
                  }`}
                  aria-pressed={ghostMode === "pacer"}
                  onClick={() => setGhostMode("pacer")}
                >
                  <span className="choice-tile-title">Lièvre</span>
                  <span className="choice-tile-hint tabular">
                    {pacerWatts} W constants
                  </span>
                </button>
              </div>

              {ghostMode === "pacer" && (
                <div className="slider-field">
                  <div className="slider-field-header">
                    <label htmlFor={wattsId}>Puissance cible du lièvre</label>
                    <span className="slider-field-value tabular">
                      {pacerWatts} W
                    </span>
                  </div>
                  <input
                    id={wattsId}
                    type="range"
                    min={100}
                    max={350}
                    step={5}
                    value={pacerWatts}
                    onChange={(e) => setPacerWatts(Number(e.target.value))}
                  />
                </div>
              )}
            </fieldset>

            {rideMode === "free" && (
              <fieldset className="option-group">
                <legend className="option-legend">Intensité des côtes</legend>
                <div className="segmented-grid segmented-grid--three">
                  {SLOPE_PRESETS.map((pct) => (
                    <button
                      key={pct}
                      type="button"
                      className={`choice-tile choice-tile--compact ${
                        slopeIntensityPct === pct ? "choice-tile--selected" : ""
                      }`}
                      aria-pressed={slopeIntensityPct === pct}
                      onClick={() => setSlopeIntensityPct(pct)}
                    >
                      <span className="choice-tile-title tabular">{pct} %</span>
                      <span className="choice-tile-hint">
                        {pct === 50
                          ? "Souple"
                          : pct === 75
                            ? "Équilibré"
                            : "Réaliste"}
                      </span>
                    </button>
                  ))}
                </div>
              </fieldset>
            )}
            {!sensors.trainerConnected && !sensors.simulatorActive && (
              <div role="status" className="inline-warning">
                Home-trainer non connecté — vérifiez Capteurs Bluetooth
              </div>
            )}

            {startError && (
              <div role="alert" className="inline-alert">
                {startError}
              </div>
            )}

            {deleteError && (
              <div role="alert" className="inline-alert">
                {deleteError}
              </div>
            )}
          </div>

          <div
            className={`modal-footer ${
              onDeleteRoute ? "modal-footer--split" : ""
            }`}
          >
            {onDeleteRoute && (
              <div className="modal-footer-danger">
                {confirmDelete ? (
                  <div className="delete-confirm-inline">
                    <button
                      type="button"
                      className="btn btn--danger btn--compact"
                      disabled={deleting || isCachingBusy}
                      onClick={() => void handleConfirmDelete()}
                    >
                      {deleting ? "Suppression…" : "Confirmer la suppression"}
                    </button>
                    <button
                      type="button"
                      className="btn btn--ghost btn--compact"
                      disabled={deleting}
                      onClick={() => {
                        setConfirmDelete(false);
                        setDeleteError(null);
                      }}
                    >
                      Annuler
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="btn-text-danger"
                    disabled={starting || isCachingBusy}
                    onClick={() => {
                      setDeleteError(null);
                      setConfirmDelete(true);
                    }}
                  >
                    Retirer ce parcours
                  </button>
                )}
              </div>
            )}
            <div className="modal-footer-actions">
              <button
                type="button"
                className="btn btn--secondary"
                onClick={onClose}
                disabled={deleting || starting}
              >
                Annuler
              </button>
              <button
                type="button"
                className="btn btn--primary btn--large"
                onClick={handleConfirm}
                disabled={starting || deleting || isCachingBusy || installingUpdate}
                data-autofocus="true"
                autoFocus
              >
                <PlayIcon size={18} />
                <span>
                  {starting
                    ? "Préparation…"
                    : hasResume && startDistanceM === resumeTargetM
                      ? "Reprendre la sortie"
                      : "Démarrer la sortie"}
                </span>
              </button>
            </div>
          </div>
        </div>
      )}
    </dialog>
  );
}
