import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { isTauriRuntime } from "../api/client";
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
  formatGrade,
  formatSpeed,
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
  const [pointerIdle, setPointerIdle] = useState(false);
  const [confirmFinishOpen, setConfirmFinishOpen] = useState(false);
  const hideTimerRef = useRef<number | null>(null);
  const cursorTimerRef = useRef<number | null>(null);
  const resumeBtnRef = useRef<HTMLButtonElement | null>(null);
  const prevWorkoutBlockRef = useRef<number | null>(null);
  const confirmTitleId = useId();

  const isPaused = telemetry.state === "paused";
  const stagePaused = isPaused || telemetry.autoPaused;
  const trainerDisconnected =
    !sensors.trainerConnected && !sensors.simulatorActive;
  const currentPauseSec = telemetry.currentPauseSec ?? 0;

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
    setPointerIdle(false);
    if (hideTimerRef.current !== null) {
      window.clearTimeout(hideTimerRef.current);
    }
    if (cursorTimerRef.current !== null) {
      window.clearTimeout(cursorTimerRef.current);
    }
    hideTimerRef.current = window.setTimeout(() => {
      setControlsVisible(false);
    }, 2400);
    cursorTimerRef.current = window.setTimeout(() => {
      setPointerIdle(true);
    }, 3000);
  }, []);

  useEffect(() => {
    revealControls();
    return () => {
      if (hideTimerRef.current !== null) {
        window.clearTimeout(hideTimerRef.current);
      }
      if (cursorTimerRef.current !== null) {
        window.clearTimeout(cursorTimerRef.current);
      }
    };
  }, [revealControls]);

  useEffect(() => {
    if (isPaused && !confirmFinishOpen) {
      resumeBtnRef.current?.focus({ preventScroll: true });
    } else if (!isPaused && !confirmFinishOpen) {
      revealControls();
    }
  }, [isPaused, confirmFinishOpen, revealControls]);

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
        if (event.repeat) {
          return;
        }
        if (
          (isPaused || confirmFinishOpen) &&
          target?.closest("button, a, [role='button']")
        ) {
          return;
        }
        event.preventDefault();
        revealControls();
        if (isPaused) {
          onResume();
        } else {
          onPause();
        }
      } else if (event.key === "Escape") {
        if (event.repeat) {
          return;
        }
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
      } else if (event.key === "f" || event.key === "F") {
        if (event.repeat) {
          return;
        }
        event.preventDefault();
        if (isTauriRuntime()) {
          const currentWindow = getCurrentWindow();
          void currentWindow
            .isFullscreen()
            .then((isFs) => currentWindow.setFullscreen(!isFs))
            .catch(() => undefined);
        } else if (document.fullscreenElement) {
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
  const displayedPowerW = isPaused
    ? 0
    : stagePaused
      ? Math.round(telemetry.powerW)
      : Math.round(telemetry.power3sW || telemetry.powerW);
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

  const hideCursor = pointerIdle && !isPaused && !confirmFinishOpen;

  return (
    <main
      className={`ride-screen ${hideCursor ? "ride-screen--cursor-hidden" : ""}`}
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
            <div className="hud-metric-block">
              <span className="hud-metric-value tabular">
                {displayedPowerW}
              </span>
              <span className="hud-metric-unit">W</span>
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
              <div className="workout-hud-row">
                <div className="workout-hud-info">
                  <span className="workout-hud-label">
                    {activeWorkout.blockLabel}
                  </span>
                  <span className="workout-hud-sep" aria-hidden="true">
                    ·
                  </span>
                  <span
                    className={`workout-target-value workout-target-value--${workoutDeltaTone} tabular`}
                  >
                    {workoutTargetW} W
                  </span>
                  <span className="workout-hud-sep" aria-hidden="true">
                    ·
                  </span>
                  <span className="workout-hud-countdown tabular">
                    {formatClock(activeWorkout.blockRemainingSec)}
                  </span>
                </div>

                <div className="workout-hud-actions">
                  <button
                    type="button"
                    className="workout-ctrl-btn tabular"
                    disabled={activeWorkout.biasPct <= 80}
                    onClick={(e) => {
                      e.currentTarget.blur();
                      onSetWorkoutBias(Math.max(80, activeWorkout.biasPct - 5));
                    }}
                    aria-label="Réduire la cible ERG de 5 pour cent"
                  >
                    -5%
                  </button>
                  <span className="workout-bias-badge tabular">
                    {activeWorkout.biasPct}%
                  </span>
                  <button
                    type="button"
                    className="workout-ctrl-btn tabular"
                    disabled={activeWorkout.biasPct >= 120}
                    onClick={(e) => {
                      e.currentTarget.blur();
                      onSetWorkoutBias(Math.min(120, activeWorkout.biasPct + 5));
                    }}
                    aria-label="Augmenter la cible ERG de 5 pour cent"
                  >
                    +5%
                  </button>
                  <button
                    type="button"
                    className="workout-ctrl-btn workout-ctrl-btn--skip"
                    disabled={activeWorkout.completed}
                    onClick={(e) => {
                      e.currentTarget.blur();
                      onSkipWorkoutBlock();
                    }}
                    aria-label="Bloc suivant"
                    title="Bloc suivant"
                  >
                    <SkipForwardIcon size={14} />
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
            </section>
          )}

          {trainerDisconnected && !isPaused ? (
            <div role="alert" className="trainer-disconnected-banner">
              <span className="trainer-disconnected-dot" aria-hidden="true" />
              <span>Home-trainer déconnecté — reconnexion en cours…</span>
            </div>
          ) : (
            telemetry.autoPaused &&
            !isPaused && (
              <div role="status" className="autopause-banner">
                <span className="autopause-dot" aria-hidden="true" />
                <span className="tabular">
                  {currentPauseSec >= 1
                    ? `Pause automatique (${formatClock(currentPauseSec)}) — reprenez le pédalage pour continuer`
                    : "Pause automatique — reprenez le pédalage pour continuer"}
                </span>
              </div>
            )
          )}

          {!isPaused && (
            <div
              className={`cockpit-controls ${
                controlsVisible && !pointerIdle
                  ? "cockpit-controls--visible"
                  : ""
              }`}
            >
              <span className="cockpit-route-name">{route.name}</span>

              <div className="cockpit-control-actions">
                <button
                  type="button"
                  className="btn btn--secondary"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    onPause();
                  }}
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
                        onClick={(e) => {
                          e.currentTarget.blur();
                          onChangeSlopeIntensity(pct);
                        }}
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
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setConfirmFinishOpen(true);
                  }}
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
            </div>

            <div className="hud-grade-block">
              <div className="hud-grade-row">
                <svg
                  width="30"
                  height="20"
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
            </div>
          </div>

          <div className="hud-progress-line">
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
              <span className="hud-progress-label">Parcouru</span>
              <span className="hud-progress-val tabular">
                {formatDistanceKm(telemetry.distanceM)} km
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
              {currentPauseSec >= 1
                ? ` · En pause depuis ${formatClock(currentPauseSec)}`
                : ""}
            </p>
            <div className="pause-actions">
              <button
                ref={resumeBtnRef}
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
        <SimulatorBar
          livePowerW={sensors.livePowerW}
          liveCadenceRpm={sensors.liveCadenceRpm}
          liveHrBpm={sensors.liveHrBpm}
          onChangeInput={onSimulatorInput}
        />
      )}

      <div className="cockpit-bottom-strip">
        <ElevationProfile
          variant="cockpit"
          points={profilePoints}
          totalDistanceM={route.distanceM}
          currentDistanceM={telemetry.distanceM}
          ghostDistanceM={telemetry.ghostDistanceM}
          ghostDeltaSec={telemetry.ghostDeltaSec}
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
              data-autofocus="true"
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
