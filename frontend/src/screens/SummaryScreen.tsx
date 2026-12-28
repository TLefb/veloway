import { ElevationProfile } from "../components/ElevationProfile";
import { TrophyIcon } from "../components/Icons";
import type { ProfilePreviewPoint, RideRecord } from "../types";
import {
  formatDateFr,
  formatDistanceKm,
  formatDuration,
  formatElevation,
  formatSpeed,
} from "../utils/format";

interface SummaryScreenProps {
  record: RideRecord;
  routeProfilePoints?: ProfilePreviewPoint[];
  onBackHome: () => void;
}

export function SummaryScreen({
  record,
  routeProfilePoints = [],
  onBackHome,
}: SummaryScreenProps) {
  const improvementSec =
    record.isPersonalBest && record.previousBestSec !== null
      ? Math.max(0, Math.round(record.previousBestSec - record.durationSec))
      : null;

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
          <div>
            <h1 className="summary-title">{record.routeName}</h1>
            <p className="summary-date">
              {formatDateFr(record.startedAtIso)} —{" "}
              {formatDistanceKm(record.distanceM)} km — +
              {formatElevation(record.elevationGainM)}
            </p>
          </div>
        </header>

        <dl className="summary-stats-grid">
          <div className="summary-stat">
            <dt>Durée</dt>
            <dd className="tabular">{formatDuration(record.durationSec)}</dd>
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
              </span>
            </dd>
          </div>
        </dl>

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
          <button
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
