import { useCallback, useEffect, useId, useRef, useState } from "react";
import { ElevationProfile } from "../components/ElevationProfile";
import {
  CloseIcon,
  FlagIcon,
  HeartIcon,
  PauseIcon,
  PlayIcon,
  SkipForwardIcon,
} from "../components/Icons";
import { RouteMinimap } from "../components/RouteMinimap";
import { SimulatorBar } from "../components/SimulatorBar";
import { StreetViewStage } from "../components/StreetViewStage";
import { VideoStage } from "../components/VideoStage";
import { useModalDialog } from "../hooks/useModalDialog";
import type {
  RideTelemetry,
  RouteDetail,
  SensorState,
  SimulatorInput,
} from "../types";
import { playMilestoneChime } from "../utils/audio";
import {
  formatClock,
  formatDistanceKm,
  formatElevation,
  formatEta,
  formatGrade,
  formatSpeed,
  formatWattsPerKg,
  getHrZoneColor,
  getSlopeColor,
} from "../utils/format";

interface RideScreenProps {
  route: RouteDetail;
  telemetry: RideTelemetry;
  sensors: SensorState;
  slopeIntensityPct: number;
  finishing: boolean;
  onPause: () => void;
  onResume: () => void;
  onChangeSlopeIntensity: (pct: number) => void;
  onSetWorkoutBias: (biasPct: number) => void;
  onSkipWorkoutBlock: () => void;
  onFinish: () => void;
  onSimulatorInput: (input: SimulatorInput) => void;
}

const SLOPE_OPTIONS = [50, 75, 100] as const;

export function RideScreen({
  route,
  telemetry,
  sensors,
  slopeIntensityPct,
  finishing,
  onPause,
  onResume,
  onChangeSlopeIntensity,
  onSetWorkoutBias,
  onSkipWorkoutBlock,
  onFinish,
  onSimulatorInput,
}: RideScreenProps) {
  const [controlsVisible, setControlsVisible] = useState(true);
  const [confirmFinishOpen, setConfirmFinishOpen] = useState(false);
  const [zoomed3km, setZoomed3km] = useState(false);
  const hideTimerRef = useRef<number | null>(null);
  const prevWorkoutBlockRef = useRef<number | null>(null);
  const confirmTitleId = useId();

  const isPaused = telemetry.state === "paused";
  const stagePaused = isPaused || telemetry.autoPaused;

  useEffect(() => {
    const idx = telemetry.workout?.blockIndex ?? null;
    if (
      idx !== null &&
      prevWorkoutBlockRef.current !== null &&
      idx !== prevWorkoutBlockRef.current
    ) {
      playMilestoneChime();
    }
    prevWorkoutBlockRef.current = idx;
  }, [telemetry.workout?.blockIndex]);

  const { dialogRef: finishDialogRef, dialogProps: finishDialogProps } =
    useModalDialog({
      open: confirmFinishOpen,
      onClose: () => setConfirmFinishOpen(false),
    });

  const revealControls = useCallback(() => {
    setControlsVisible(true);
    if (hideTimerRef.current !== null) {
      window.clearTimeout(hideTimerRef.current);
    }
    hideTimerRef.current = window.setTimeout(() => {
      setControlsVisible(false);
    }, 3600);
  }, []);

  useEffect(() => {
    revealControls();
    return () => {
      if (hideTimerRef.current !== null) {
        window.clearTimeout(hideTimerRef.current);
      }
    };
  }, [revealControls]);

  const activeWorkout = telemetry.workout;

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (confirmFinishOpen) {
        return;
      }
      if (event.ctrlKey || event.metaKey || event.altKey) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }

      if (event.code === "Space") {
        event.preventDefault();
        revealControls();
        if (isPaused) {
          onResume();
        } else {
          onPause();
        }
      } else if (event.key === "Escape") {
        event.preventDefault();
        revealControls();
        if (!isPaused) {
          onPause();
        } else {
          setConfirmFinishOpen(true);
        }
      } else if (
        event.key === "+" ||
        event.key === "=" ||
        event.key === "ArrowUp"
      ) {
        event.preventDefault();
        revealControls();
        if (activeWorkout) {
          onSetWorkoutBias(Math.min(120, activeWorkout.biasPct + 5));
        } else {
          onChangeSlopeIntensity(Math.min(100, slopeIntensityPct + 5));
        }
      } else if (event.key === "-" || event.key === "ArrowDown") {
        event.preventDefault();
        revealControls();
        if (activeWorkout) {
          onSetWorkoutBias(Math.max(80, activeWorkout.biasPct - 5));
        } else {
          onChangeSlopeIntensity(Math.max(25, slopeIntensityPct - 5));
        }
      } else if (event.key === "z" || event.key === "Z") {
        event.preventDefault();
        setZoomed3km((prev) => !prev);
      } else if (event.key === "f" || event.key === "F") {
        event.preventDefault();
        if (document.fullscreenElement) {
          void document.exitFullscreen().catch(() => undefined);
        } else if (
          typeof document.documentElement.requestFullscreen === "function"
        ) {
          void document.documentElement.requestFullscreen().catch(() => undefined);
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [
    activeWorkout,
    confirmFinishOpen,
    isPaused,
    onChangeSlopeIntensity,
    onPause,
    onResume,
    onSetWorkoutBias,
    revealControls,
    slopeIntensityPct,
  ]);

  const slopeColor = getSlopeColor(telemetry.gradePct);
  const hrZoneColor = getHrZoneColor(telemetry.hrZone);
  const clampedSlopeAngle = Math.max(-20, Math.min(20, telemetry.gradePct * 1.4));
  const displayedPowerW = Math.round(telemetry.power3sW || telemetry.powerW);
  const showUpcomingGrade =
    Math.abs(telemetry.upcomingGradePct - telemetry.gradePct) >= 1.5 ||
    telemetry.upcomingGradePct >= 4.0;
  const upcomingSlopeColor = getSlopeColor(telemetry.upcomingGradePct);
  const showRemainingClimb = (telemetry.remainingElevationGainM ?? 0) >= 20;
  const showVam =
    telemetry.vamMph !== null &&
    telemetry.vamMph !== undefined &&
    telemetry.vamMph >= 150;
  const workoutTargetW = activeWorkout
    ? Math.round(activeWorkout.targetWatts)
    : 0;
  const workoutDeltaW = activeWorkout ? displayedPowerW - workoutTargetW : 0;
  const workoutDeltaTone =
    Math.abs(workoutDeltaW) <= 10
      ? "on-target"
      : Math.abs(workoutDeltaW) <= 25
        ? "near"
        : "off";
  const workoutBlockProgressPct = activeWorkout
    ? Math.min(
        100,
        Math.max(
          0,
          (activeWorkout.blockElapsedSec /
            Math.max(1, activeWorkout.blockDurationSec)) *
            100
        )
      )
    : 0;

  const profilePoints =
    route.points.length >= 2
      ? route.points.map((pt) => ({
          distM: pt.distM,
          altM: pt.altM,
          gradePct: pt.gradePct,
        }))
      : route.profilePreview;

  return (
    <main
      className="ride-screen"
      onPointerMove={revealControls}
      onPointerDown={revealControls}
    >
      <h1 className="visually-hidden">Sortie en cours : {route.name}</h1>

      {route.visualMode === "video" ? (
        <VideoStage
          videoUrl={route.videoUrl}
          routeName={route.name}
          region={route.region}
          speedKmh={telemetry.speedKmh}
          gradePct={telemetry.gradePct}
          altitudeM={telemetry.altitudeM}
          videoTargetSec={telemetry.videoTargetSec}
          videoPlaybackRate={telemetry.videoPlaybackRate}
          paused={stagePaused}
        />
      ) : (
        <StreetViewStage
          currentPanoUrl={telemetry.currentPanoUrl}
          nextPanoUrls={telemetry.nextPanoUrls}
          routeName={route.name}
          region={route.region}
          distanceM={telemetry.distanceM}
          gradePct={telemetry.gradePct}
          altitudeM={telemetry.altitudeM}
          bearingDeg={telemetry.bearingDeg}
          paused={stagePaused}
        />
      )}

      <div className="cockpit-top-row">
        <section className="hud-cluster hud-cluster--left" aria-label="Vitesse, puissance et cadence">
          <div className="hud-primary-speed">
            <span className="hud-huge-value tabular">
              {formatSpeed(telemetry.speedKmh)}
            </span>
            <span className="hud-unit">km/h</span>
          </div>

          <div className="hud-secondary-pair">
            <div className="hud-power-col">
              <div className="hud-metric-block">
                <span className="hud-metric-value tabular">
                  {displayedPowerW}
                </span>
                <span className="hud-metric-unit">W</span>
              </div>
              <span className="hud-wkg-sub tabular">
                {formatWattsPerKg(telemetry.wattsPerKg)} W/kg
              </span>
            </div>
            <div className="hud-metric-divider" aria-hidden="true" />
            <div className="hud-metric-block">
              <span className="hud-metric-value tabular">
                {Math.round(telemetry.cadenceRpm)}
              </span>
              <span className="hud-metric-unit">rpm</span>
            </div>
          </div>
        </section>

        <div className="cockpit-center-stack">
          {!isPaused && activeWorkout && (
            <section
              className="workout-hud"
              aria-label={`Séance ERG : ${activeWorkout.workoutName}`}
            >
              <div className="workout-hud-top">
                <div className="workout-hud-title-row">
                  <span className="workout-hud-label">
                    {activeWorkout.blockLabel}
                  </span>
                  <span className="workout-hud-step tabular">
                    {activeWorkout.blockIndex + 1}/{activeWorkout.totalBlocks}
                  </span>
                  {activeWorkout.cadenceHintRpm !== null && (
                    <span className="workout-cadence-pill tabular">
                      {activeWorkout.cadenceHintRpm} rpm
                    </span>
                  )}
                </div>
                <span className="workout-hud-countdown tabular">
                  {formatClock(activeWorkout.blockRemainingSec)}
                </span>
              </div>

              <div className="workout-hud-main">
                <div className="workout-target-readout">
                  <span className="workout-target-value tabular">
                    {workoutTargetW} W
                  </span>
                  <span
                    className={`workout-delta-pill workout-delta-pill--${workoutDeltaTone} tabular`}
                  >
                    {Math.abs(workoutDeltaW) <= 8
                      ? "Dans la cible"
                      : `${workoutDeltaW > 0 ? "+" : ""}${workoutDeltaW} W`}
                  </span>
                </div>

                <div className="workout-hud-actions">
                  <button
                    type="button"
                    className="workout-ctrl-btn tabular"
                    disabled={activeWorkout.biasPct <= 80}
                    onClick={() =>
                      onSetWorkoutBias(Math.max(80, activeWorkout.biasPct - 5))
                    }
                    aria-label="Réduire la cible ERG de 5 pour cent"
                  >
                    -5 %
                  </button>
                  {activeWorkout.biasPct !== 100 && (
                    <span className="workout-bias-badge tabular">
                      {activeWorkout.biasPct} %
                    </span>
                  )}
                  <button
                    type="button"
                    className="workout-ctrl-btn tabular"
                    disabled={activeWorkout.biasPct >= 120}
                    onClick={() =>
                      onSetWorkoutBias(Math.min(120, activeWorkout.biasPct + 5))
                    }
                    aria-label="Augmenter la cible ERG de 5 pour cent"
                  >
                    +5 %
                  </button>
                  <button
                    type="button"
                    className="workout-ctrl-btn workout-ctrl-btn--skip"
                    disabled={activeWorkout.completed}
                    onClick={onSkipWorkoutBlock}
                  >
                    <SkipForwardIcon size={14} />
                    <span>Bloc suivant</span>
                  </button>
                </div>
              </div>

              <div className="workout-progress-blocks" aria-hidden="true">
                {activeWorkout.blocks.length > 0 ? (
                  activeWorkout.blocks.map((blk, idx) => {
                    const flexGrow = Math.max(1, blk.durationSec);
                    const fillPct =
                      idx < activeWorkout.blockIndex || activeWorkout.completed
                        ? 100
                        : idx === activeWorkout.blockIndex
                          ? workoutBlockProgressPct
                          : 0;
                    return (
                      <div
                        key={idx}
                        className={`workout-block-track ${
                          idx === activeWorkout.blockIndex &&
                          !activeWorkout.completed
                            ? "workout-block-track--active"
                            : ""
                        }`}
                        style={{ flexGrow }}
                      >
                        <div
                          className="workout-progress-fill"
                          style={{ width: `${fillPct.toFixed(1)}%` }}
                        />
                      </div>
                    );
                  })
                ) : (
                  <div className="workout-progress-track">
                    <div
                      className="workout-progress-fill"
                      style={{ width: `${workoutBlockProgressPct.toFixed(1)}%` }}
                    />
                  </div>
                )}
              </div>

              <div className="workout-hud-footer">
                <span className="workout-next-preview tabular">
                  {activeWorkout.nextBlockLabel
                    ? `Suivant : ${activeWorkout.nextBlockLabel} · ${Math.round(activeWorkout.nextTargetWatts ?? 0)} W`
                    : activeWorkout.completed
                      ? "Séance terminée"
                      : "Dernier bloc"}
                </span>
                <span className="workout-name-sub">
                  {activeWorkout.workoutName}
                </span>
              </div>
            </section>
          )}

          {telemetry.autoPaused && !isPaused && (
            <div role="status" className="autopause-banner">
              <span className="autopause-dot" aria-hidden="true" />
              <span>
                Pause automatique — reprenez le pédalage pour continuer
              </span>
            </div>
          )}

          {!isPaused && (
            <div
              className={`cockpit-controls ${
                controlsVisible ? "cockpit-controls--visible" : ""
              }`}
            >
              <span className="cockpit-route-name">{route.name}</span>

              <div className="cockpit-control-actions">
                <button
                  type="button"
                  className="btn btn--secondary"
                  onClick={onPause}
                >
                  <PauseIcon size={16} />
                  <span>Mettre en pause</span>
                </button>

                {!activeWorkout && (
                  <div
                    className="slope-toggle-group"
                    role="group"
                    aria-label="Intensité des côtes"
                  >
                    {SLOPE_OPTIONS.map((pct) => (
                      <button
                        key={pct}
                        type="button"
                        className={`slope-toggle-btn tabular ${
                          slopeIntensityPct === pct
                            ? "slope-toggle-btn--active"
                            : ""
                        }`}
                        aria-pressed={slopeIntensityPct === pct}
                        onClick={() => onChangeSlopeIntensity(pct)}
                      >
                        {pct} %
                      </button>
                    ))}
                    {!(SLOPE_OPTIONS as readonly number[]).includes(
                      slopeIntensityPct
                    ) && (
                      <span className="slope-toggle-btn slope-toggle-btn--active tabular">
                        {slopeIntensityPct} %
                      </span>
                    )}
                  </div>
                )}

                <button
                  type="button"
                  className="btn btn--danger"
                  onClick={() => setConfirmFinishOpen(true)}
                >
                  <FlagIcon size={16} />
                  <span>Terminer la sortie</span>
                </button>
              </div>
            </div>
          )}
        </div>

        <section className="hud-cluster hud-cluster--right" aria-label="Fréquence cardiaque, pente et progression">
          <div className="hud-right-top">
            <div className="hud-hr-block">
              <div className="hud-hr-line">
                <HeartIcon
                  size={20}
                  style={{ color: telemetry.heartRateBpm !== null ? hrZoneColor : "#9AA5B1" }}
                />
                <span className="hud-hr-value tabular">
                  {telemetry.heartRateBpm !== null
                    ? Math.round(telemetry.heartRateBpm)
                    : "--"}
                </span>
                <span className="hud-metric-unit">bpm</span>
                {telemetry.hrZone !== null && (
                  <span
                    className="hud-zone-badge tabular"
                    style={{ borderColor: hrZoneColor, color: hrZoneColor }}
                  >
                    Z{telemetry.hrZone}
                  </span>
                )}
              </div>

              <div className="hr-zone-bar" aria-hidden="true">
                {[1, 2, 3, 4, 5].map((zone) => (
                  <span
                    key={zone}
                    className={`hr-zone-segment ${
                      telemetry.hrZone === zone ? "hr-zone-segment--active" : ""
                    }`}
                    style={{
                      backgroundColor:
                        telemetry.hrZone !== null && zone <= telemetry.hrZone
                          ? getHrZoneColor(zone)
                          : "rgba(243, 245, 247, 0.14)",
                    }}
                  />
                ))}
              </div>
            </div>

            <div className="hud-grade-block">
              <div className="hud-grade-row">
                <svg
                  width="32"
                  height="22"
                  viewBox="0 0 32 22"
                  aria-hidden="true"
                  className="slope-indicator-svg"
                >
                  <line
                    x1="3"
                    y1="17"
                    x2="29"
                    y2="17"
                    stroke="rgba(243, 245, 247, 0.25)"
                    strokeWidth="1.5"
                  />
                  <g
                    transform={`rotate(${-clampedSlopeAngle.toFixed(1)} 16 14)`}
                  >
                    <line
                      x1="4"
                      y1="14"
                      x2="28"
                      y2="14"
                      stroke={slopeColor}
                      strokeWidth="2.8"
                      strokeLinecap="round"
                    />
                  </g>
                </svg>
                <span
                  className="hud-grade-value tabular"
                  style={{ color: slopeColor }}
                >
                  {formatGrade(telemetry.gradePct)}
                </span>
              </div>
              <span className="hud-altitude-sub tabular">
                Alt. {formatElevation(telemetry.altitudeM)}
              </span>
              {(showRemainingClimb || showVam) && (
                <div className="hud-climb-tags">
                  {showRemainingClimb && (
                    <span className="hud-climb-tag tabular">
                      Reste +{formatElevation(telemetry.remainingElevationGainM)}
                    </span>
                  )}
                  {showVam && telemetry.vamMph !== null && (
                    <span className="hud-climb-tag hud-climb-tag--vam tabular">
                      {Math.round(telemetry.vamMph)} m/h VAM
                    </span>
                  )}
                </div>
              )}
              {showUpcomingGrade && (
                <span
                  className="hud-upcoming-grade tabular"
                  style={{
                    color: upcomingSlopeColor,
                    borderColor: upcomingSlopeColor,
                  }}
                >
                  300 m : {formatGrade(telemetry.upcomingGradePct)}
                </span>
              )}
            </div>
          </div>

          <div className="hud-progress-line hud-progress-line--four">
            <div className="hud-progress-cell">
              <span className="hud-progress-label">Restant</span>
              <span className="hud-progress-val tabular">
                {formatDistanceKm(telemetry.remainingM)} km
              </span>
            </div>
            <div className="hud-progress-cell">
              <span className="hud-progress-label">Temps</span>
              <span className="hud-progress-val tabular">
                {formatClock(telemetry.elapsedSec)}
              </span>
            </div>
            <div className="hud-progress-cell">
              <span className="hud-progress-label">D+</span>
              <span className="hud-progress-val tabular">
                +{formatElevation(telemetry.elevationGainSoFarM)}
              </span>
            </div>
            <div className="hud-progress-cell">
              <span className="hud-progress-label">
                {telemetry.etaSec !== null && telemetry.etaSec > 0
                  ? "Arrivée"
                  : "Parcouru"}
              </span>
              <span className="hud-progress-val tabular">
                {telemetry.etaSec !== null && telemetry.etaSec > 0
                  ? formatEta(telemetry.etaSec)
                  : `${formatDistanceKm(telemetry.distanceM)} km`}
              </span>
            </div>
          </div>
        </section>
      </div>

      {isPaused && !confirmFinishOpen && (
        <div className="pause-overlay">
          <div className="pause-card">
            <h2 className="pause-title">Sortie en pause</h2>
            <p className="pause-summary tabular">
              {formatDistanceKm(telemetry.distanceM)} km parcourus en{" "}
              {formatClock(telemetry.elapsedSec)} — Moyenne{" "}
              {formatSpeed(telemetry.avgSpeedKmh)} km/h ({Math.round(telemetry.avgPowerW)} W)
            </p>
            <div className="pause-actions">
              <button
                type="button"
                className="btn btn--primary btn--large"
                onClick={onResume}
              >
                <PlayIcon size={18} />
                <span>Reprendre</span>
              </button>
              <button
                type="button"
                className="btn btn--secondary btn--large"
                onClick={() => setConfirmFinishOpen(true)}
              >
                <FlagIcon size={18} />
                <span>Terminer la sortie</span>
              </button>
            </div>
            <p className="pause-shortcuts" aria-label="Raccourcis clavier">
              <span className="pause-shortcut-item">
                <kbd>Espace</kbd> Pause
              </span>
              <span className="pause-shortcut-item">
                <kbd>↑</kbd>/<kbd>↓</kbd> Intensité
              </span>
              <span className="pause-shortcut-item">
                <kbd>Z</kbd> Zoom 3 km
              </span>
              <span className="pause-shortcut-item">
                <kbd>F</kbd> Plein écran
              </span>
              <span className="pause-shortcut-item">
                <kbd>Échap</kbd> Terminer
              </span>
            </p>
          </div>
        </div>
      )}

      {!isPaused && (
        <RouteMinimap
          points={route.points}
          riderLat={telemetry.lat}
          riderLon={telemetry.lon}
          bearingDeg={telemetry.bearingDeg}
          distanceM={telemetry.distanceM}
          ghostDistanceM={telemetry.ghostDistanceM}
        />
      )}

      {sensors.simulatorActive && (
        <SimulatorBar onChangeInput={onSimulatorInput} />
      )}

      <div className="cockpit-bottom-strip">
        <ElevationProfile
          variant="cockpit"
          points={profilePoints}
          totalDistanceM={route.distanceM}
          currentDistanceM={telemetry.distanceM}
          ghostDistanceM={telemetry.ghostDistanceM}
          ghostDeltaSec={telemetry.ghostDeltaSec}
          zoomed3km={zoomed3km}
          onToggleZoom={() => setZoomed3km((prev) => !prev)}
        />
      </div>

      <dialog
        ref={finishDialogRef}
        className="modal-dialog modal-dialog--confirm"
        aria-labelledby={confirmTitleId}
        {...finishDialogProps}
      >
        <div className="modal-shell">
          <div className="modal-header">
            <h1 id={confirmTitleId} className="modal-title">
              Terminer la sortie ?
            </h1>
            <button
              type="button"
              className="icon-btn"
              onClick={() => setConfirmFinishOpen(false)}
              aria-label="Fermer la fenêtre"
            >
              <CloseIcon size={20} />
            </button>
          </div>
          <div className="modal-body">
            <p className="confirm-text">
              Votre sortie sur <strong>{route.name}</strong> sera enregistrée dans votre historique local ({formatDistanceKm(telemetry.distanceM)} km en {formatClock(telemetry.elapsedSec)}).
            </p>
          </div>
          <div className="modal-footer">
            <button
              type="button"
              className="btn btn--secondary"
              onClick={() => setConfirmFinishOpen(false)}
              autoFocus
            >
              Continuer
            </button>
            <button
              type="button"
              className="btn btn--primary"
              disabled={finishing}
              onClick={() => {
                setConfirmFinishOpen(false);
                onFinish();
              }}
            >
              <FlagIcon size={16} />
              <span>{finishing ? "Enregistrement…" : "Terminer la sortie"}</span>
            </button>
          </div>
        </div>
      </dialog>
    </main>
  );
}
