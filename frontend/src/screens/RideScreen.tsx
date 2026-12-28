import { useCallback, useEffect, useId, useRef, useState } from "react";
import { ElevationProfile } from "../components/ElevationProfile";
import {
  CloseIcon,
  FlagIcon,
  HeartIcon,
  PauseIcon,
  PlayIcon,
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
  onFinish,
  onSimulatorInput,
}: RideScreenProps) {
  const [controlsVisible, setControlsVisible] = useState(true);
  const [confirmFinishOpen, setConfirmFinishOpen] = useState(false);
  const hideTimerRef = useRef<number | null>(null);
  const confirmTitleId = useId();

  const isPaused = telemetry.state === "paused";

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

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (confirmFinishOpen) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT")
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
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [confirmFinishOpen, isPaused, onPause, onResume, revealControls]);

  const slopeColor = getSlopeColor(telemetry.gradePct);
  const hrZoneColor = getHrZoneColor(telemetry.hrZone);
  const clampedSlopeAngle = Math.max(-20, Math.min(20, telemetry.gradePct * 1.4));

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
          paused={isPaused}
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
          paused={isPaused}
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
                {Math.round(telemetry.powerW)}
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

              <div className="slope-toggle-group" role="group" aria-label="Intensité des côtes">
                {SLOPE_OPTIONS.map((pct) => (
                  <button
                    key={pct}
                    type="button"
                    className={`slope-toggle-btn tabular ${
                      slopeIntensityPct === pct ? "slope-toggle-btn--active" : ""
                    }`}
                    aria-pressed={slopeIntensityPct === pct}
                    onClick={() => onChangeSlopeIntensity(pct)}
                  >
                    {pct} %
                  </button>
                ))}
              </div>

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
