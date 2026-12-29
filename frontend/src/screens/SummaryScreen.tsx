import { useEffect, useRef, useState } from "react";
import { ElevationProfile } from "../components/ElevationProfile";
import { DownloadIcon, TrophyIcon } from "../components/Icons";
import type { ProfilePreviewPoint, RideRecord } from "../types";
import { extractErrorMessage } from "../utils/errors";
import {
  formatDateFr,
  formatDistanceKm,
  formatDuration,
  formatElevation,
  formatSpeed,
  getHrZoneColor,
} from "../utils/format";

interface SummaryScreenProps {
  record: RideRecord;
  routeProfilePoints?: ProfilePreviewPoint[];
  onExportRide: (rideId: string, format: "gpx" | "tcx") => Promise<void>;
  onBackHome: () => void;
}

const HR_ZONE_LABELS = [
  "Z1 Récup",
  "Z2 Endurance",
  "Z3 Tempo",
  "Z4 Seuil",
  "Z5 Max",
] as const;

export function SummaryScreen({
  record,
  routeProfilePoints = [],
  onExportRide,
  onBackHome,
}: SummaryScreenProps) {
  const backHomeBtnRef = useRef<HTMLButtonElement | null>(null);
  const [exportingFormat, setExportingFormat] = useState<"gpx" | "tcx" | null>(
    null
  );
  const [exportError, setExportError] = useState<string | null>(null);

  useEffect(() => {
    backHomeBtnRef.current?.focus({ preventScroll: true });
  }, []);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.repeat || event.ctrlKey || event.metaKey || event.altKey) {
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
      if (event.key === "Escape") {
        event.preventDefault();
        onBackHome();
      } else if (
        event.key === "Enter" &&
        !target?.closest("button, a, [role='button']")
      ) {
        event.preventDefault();
        onBackHome();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onBackHome]);

  const improvementSec =
    record.isPersonalBest && record.previousBestSec !== null
      ? Math.max(0, Math.round(record.previousBestSec - record.durationSec))
      : null;

  const hrZoneSec = record.hrZoneSec ?? [0, 0, 0, 0, 0];
  const totalHrZoneSec = hrZoneSec.reduce((sum, sec) => sum + sec, 0);
  const normalizedPowerW = Math.round(
    record.normalizedPowerW || record.avgPowerW
  );
  const kilojoules = Math.round(record.kilojoules ?? 0);
  const avgCadenceRpm = Math.round(record.avgCadenceRpm ?? 0);
  const pausedSec = record.pausedSec ?? 0;
  const pauseCount = record.pauseCount ?? 0;
  const avgVamMph =
    record.elevationGainM >= 50 && record.durationSec >= 60
      ? Math.round(record.elevationGainM / (record.durationSec / 3600))
      : null;

  const handleExport = async (format: "gpx" | "tcx") => {
    setExportingFormat(format);
    setExportError(null);
    try {
      await onExportRide(record.id, format);
    } catch (err: unknown) {
      setExportError(
        extractErrorMessage(err, "Impossible d'exporter le fichier de sortie.")
      );
    } finally {
      setExportingFormat(null);
    }
  };

  return (
    <main className="summary-screen">
      <article className="summary-card">
        {record.isPersonalBest && (
          <div className="pb-banner">
            <TrophyIcon size={20} />
            <span>Nouveau record personnel</span>
            {improvementSec !== null && improvementSec > 0 && (
              <span className="pb-delta tabular">
                -{formatDuration(improvementSec)} par rapport au record précédent
              </span>
            )}
          </div>
        )}

        <header className="summary-header">
          <div className="summary-header-row">
            <div>
              <h1 className="summary-title">{record.routeName}</h1>
              <p className="summary-date">
                {formatDateFr(record.startedAtIso)} —{" "}
                {formatDistanceKm(record.distanceM)} km — +
                {formatElevation(record.elevationGainM)}
              </p>
            </div>
            {record.workoutName && (
              <span className="tag-chip tag-chip--gold">
                Séance ERG : {record.workoutName}
              </span>
            )}
          </div>
        </header>

        <dl className="summary-stats-grid">
          <div className="summary-stat">
            <dt>{pausedSec >= 1 ? "Durée active" : "Durée"}</dt>
            <dd className="tabular">
              {formatDuration(record.durationSec)}
              <span className="summary-stat-sub">
                {pausedSec >= 1
                  ? `${pauseCount > 1 ? `${pauseCount} pauses` : "1 pause"} : ${formatDuration(pausedSec)} · Total ${formatDuration(record.durationSec + pausedSec)}`
                  : "Aucune pause"}
              </span>
            </dd>
          </div>
          <div className="summary-stat">
            <dt>Vitesse moyenne</dt>
            <dd className="tabular">{formatSpeed(record.avgSpeedKmh)} km/h</dd>
          </div>
          <div className="summary-stat">
            <dt>Puissance moyenne</dt>
            <dd className="tabular">
              {Math.round(record.avgPowerW)} W
              <span className="summary-stat-sub">
                Max {Math.round(record.maxPowerW)} W
              </span>
            </dd>
          </div>
          <div className="summary-stat">
            <dt>FC moyenne / max</dt>
            <dd className="tabular">
              {record.avgHrBpm !== null
                ? `${Math.round(record.avgHrBpm)} / ${Math.round(record.maxHrBpm ?? record.avgHrBpm)} bpm`
                : "--"}
              <span className="summary-stat-sub">
                D+ {formatElevation(record.elevationGainM)}
                {avgVamMph !== null ? ` · VAM ${avgVamMph} m/h` : ""}
              </span>
            </dd>
          </div>
        </dl>

        <dl className="summary-extra-grid">
          <div className="summary-extra-stat">
            <dt>Puissance normalisée (NP)</dt>
            <dd className="tabular">{normalizedPowerW} W</dd>
          </div>
          <div className="summary-extra-stat">
            <dt>Énergie</dt>
            <dd className="tabular">
              {kilojoules.toLocaleString("fr-FR")} kJ
            </dd>
          </div>
          <div className="summary-extra-stat">
            <dt>Cadence moyenne</dt>
            <dd className="tabular">{avgCadenceRpm} rpm</dd>
          </div>
        </dl>

        {totalHrZoneSec > 0 && (
          <section
            className="summary-hr-zones"
            aria-label="Répartition des zones cardiaques"
          >
            <h2 className="summary-section-title">
              Répartition des zones cardiaques (Z1–Z5)
            </h2>
            <div className="hr-zones-stacked-bar" role="img" aria-label="Zones cardiaques Z1 à Z5">
              {hrZoneSec.map((sec, idx) => {
                const pct = (sec / totalHrZoneSec) * 100;
                if (pct <= 0) {
                  return null;
                }
                return (
                  <div
                    key={idx}
                    className="hr-zones-stacked-segment"
                    style={{
                      width: `${pct.toFixed(2)}%`,
                      backgroundColor: getHrZoneColor(idx + 1),
                    }}
                    title={`${HR_ZONE_LABELS[idx]} : ${Math.round(pct)} % (${formatDuration(sec)})`}
                  />
                );
              })}
            </div>
            <ul className="hr-zones-legend">
              {hrZoneSec.map((sec, idx) => {
                const pct = Math.round((sec / totalHrZoneSec) * 100);
                return (
                  <li key={idx} className="hr-zones-legend-item tabular">
                    <span
                      className="hr-zones-legend-dot"
                      style={{ backgroundColor: getHrZoneColor(idx + 1) }}
                      aria-hidden="true"
                    />
                    <span className="hr-zones-legend-name">
                      {HR_ZONE_LABELS[idx]}
                    </span>
                    <span className="hr-zones-legend-pct">{pct} %</span>
                    <span className="hr-zones-legend-time">
                      {formatDuration(sec)}
                    </span>
                  </li>
                );
              })}
            </ul>
          </section>
        )}

        <section className="summary-chart-section" aria-label="Courbes de la sortie">
          <h2 className="summary-section-title">
            Profil, puissance et fréquence cardiaque
          </h2>
          <ElevationProfile
            variant="summary"
            points={routeProfilePoints}
            totalDistanceM={record.distanceM}
            samples={record.samples}
          />
        </section>

        <div className="summary-footer">
          <div className="summary-export-actions">
            <button
              type="button"
              className="btn btn--secondary"
              disabled={exportingFormat !== null}
              onClick={() => void handleExport("gpx")}
            >
              <DownloadIcon size={16} />
              <span>
                {exportingFormat === "gpx" ? "Export GPX…" : "Exporter GPX"}
              </span>
            </button>
            <button
              type="button"
              className="btn btn--secondary"
              disabled={exportingFormat !== null}
              onClick={() => void handleExport("tcx")}
            >
              <DownloadIcon size={16} />
              <span>
                {exportingFormat === "tcx" ? "Export TCX…" : "Exporter TCX"}
              </span>
            </button>
            {exportError && (
              <span role="alert" className="summary-export-error">
                {exportError}
              </span>
            )}
          </div>

          <button
            ref={backHomeBtnRef}
            type="button"
            className="btn btn--primary btn--large"
            onClick={onBackHome}
          >
            Retour aux parcours
          </button>
        </div>
      </article>
    </main>
  );
}
