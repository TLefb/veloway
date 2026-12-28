import { useEffect, useId, useState } from "react";
import { useModalDialog } from "../hooks/useModalDialog";
import type { GhostConfig, RouteSummary } from "../types";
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
import { CloseIcon, PlayIcon, RoadIcon, TrophyIcon } from "./Icons";

interface StartRideDialogProps {
  route: RouteSummary | null;
  defaultSlopeIntensityPct: number;
  starting: boolean;
  onClose: () => void;
  onStart: (
    route: RouteSummary,
    ghost: GhostConfig,
    slopeIntensityPct: number
  ) => void;
}

type GhostMode = "none" | "personalBest" | "pacer";

const SLOPE_PRESETS = [50, 75, 100] as const;

export function StartRideDialog({
  route,
  defaultSlopeIntensityPct,
  starting,
  onClose,
  onStart,
}: StartRideDialogProps) {
  const open = route !== null;
  const { dialogRef, dialogProps } = useModalDialog({ open, onClose });
  const titleId = useId();
  const wattsId = useId();

  const [ghostMode, setGhostMode] = useState<GhostMode>("none");
  const [pacerWatts, setPacerWatts] = useState<number>(190);
  const [slopeIntensityPct, setSlopeIntensityPct] = useState<number>(
    defaultSlopeIntensityPct
  );

  useEffect(() => {
    if (!route) {
      return;
    }
    setGhostMode(route.bestTimeSec !== null ? "personalBest" : "none");
    setSlopeIntensityPct(defaultSlopeIntensityPct);
  }, [route, defaultSlopeIntensityPct]);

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
    onStart(route, ghost, slopeIntensityPct);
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
              aria-label="Fermer la fenêtre"
            >
              <CloseIcon size={20} />
            </button>
          </div>

          <div className="modal-body">
            <div className="start-profile-box">
              <ElevationProfile
                variant="card"
                points={route.profilePreview}
                totalDistanceM={route.distanceM}
              />
            </div>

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
          </div>

          <div className="modal-footer">
            <button type="button" className="btn btn--secondary" onClick={onClose}>
              Annuler
            </button>
            <button
              type="button"
              className="btn btn--primary btn--large"
              onClick={handleConfirm}
              disabled={starting}
              autoFocus
            >
              <PlayIcon size={18} />
              <span>{starting ? "Préparation…" : "Démarrer la sortie"}</span>
            </button>
          </div>
        </div>
      )}
    </dialog>
  );
}
