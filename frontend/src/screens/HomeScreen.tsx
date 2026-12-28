import { useMemo, useState } from "react";
import { resolveMediaUrl } from "../api/client";
import { ElevationProfile } from "../components/ElevationProfile";
import {
  MountainIcon,
  PlayIcon,
  PlusIcon,
  RoadIcon,
  SettingsIcon,
  StarIcon,
  TrophyIcon,
} from "../components/Icons";
import { SensorStatusBar } from "../components/SensorStatusBar";
import type { RideRecord, RouteSummary, SensorState } from "../types";
import {
  formatDateFr,
  formatDifficultyLabel,
  formatDistanceKm,
  formatDuration,
  formatElevation,
  formatGrade,
  formatMinutesEstimate,
  formatRouteLocation,
  formatSpeed,
  formatVisualModeLabel,
} from "../utils/format";

interface HomeScreenProps {
  routes: RouteSummary[];
  history: RideRecord[];
  sensors: SensorState;
  riderName: string;
  loading: boolean;
  onScanSensors: () => void;
  onOpenCatalog: () => void;
  onOpenSettings: () => void;
  onSelectRoute: (route: RouteSummary) => void;
  onToggleFavorite: (route: RouteSummary) => void;
  onSelectHistory: (record: RideRecord) => void;
}

type HomeFilter =
  | "tous"
  | "plat"
  | "vallonne"
  | "montagne"
  | "favoris"
  | "historique";

const FILTERS: { id: HomeFilter; label: string }[] = [
  { id: "tous", label: "Tous" },
  { id: "plat", label: "Plat" },
  { id: "vallonne", label: "Vallonné" },
  { id: "montagne", label: "Montagne" },
  { id: "favoris", label: "Favoris" },
  { id: "historique", label: "Historique" },
];

function isFrenchRoute(route: RouteSummary): boolean {
  const country = route.country.trim().toLowerCase();
  return country === "france" || country === "fr";
}

function compareRoutes(a: RouteSummary, b: RouteSummary): number {
  if (a.favorite !== b.favorite) {
    return a.favorite ? -1 : 1;
  }
  const aVideo = a.visualMode === "video" ? 0 : 1;
  const bVideo = b.visualMode === "video" ? 0 : 1;
  if (aVideo !== bVideo) {
    return aVideo - bVideo;
  }
  const aFrench = isFrenchRoute(a) ? 0 : 1;
  const bFrench = isFrenchRoute(b) ? 0 : 1;
  return aFrench - bFrench;
}

export function HomeScreen({
  routes,
  history,
  sensors,
  riderName,
  loading,
  onScanSensors,
  onOpenCatalog,
  onOpenSettings,
  onSelectRoute,
  onToggleFavorite,
  onSelectHistory,
}: HomeScreenProps) {
  const [filter, setFilter] = useState<HomeFilter>("tous");

  const sortedRoutes = useMemo(
    () => [...routes].sort(compareRoutes),
    [routes]
  );

  const featuredRoute = sortedRoutes[0] ?? null;

  const filteredRoutes = useMemo(() => {
    switch (filter) {
      case "plat":
        return sortedRoutes.filter((r) => r.difficulty === "plat");
      case "vallonne":
        return sortedRoutes.filter((r) => r.difficulty === "vallonne");
      case "montagne":
        return sortedRoutes.filter((r) => r.difficulty === "montagne");
      case "favoris":
        return sortedRoutes.filter((r) => r.favorite);
      case "tous":
        return sortedRoutes;
      case "historique":
        return [];
    }
  }, [sortedRoutes, filter]);

  const featuredThumb = featuredRoute
    ? resolveMediaUrl(featuredRoute.thumbnailUrl)
    : null;

  return (
    <div className="home-layout">
      <a href="#main-content" className="skip-link visually-hidden">
        Aller au contenu principal
      </a>

      <header className="top-bar">
        <div className="brand-mark">
          <svg
            width="28"
            height="28"
            viewBox="0 0 28 28"
            fill="none"
            aria-hidden="true"
            className="brand-emblem"
          >
            <circle cx="14" cy="14" r="12" stroke="#E8B923" strokeWidth="2.2" />
            <path
              d="M6.5 18.5L11.5 11L15 15.5L18.5 10L21.5 18.5"
              stroke="#F3F5F7"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
          <span className="brand-name">Veloway</span>
        </div>

        <SensorStatusBar sensors={sensors} onScan={onScanSensors} />

        <div className="top-bar-actions">
          <button
            type="button"
            className="btn btn--secondary"
            onClick={onOpenCatalog}
          >
            <PlusIcon size={17} />
            <span>Ajouter des parcours</span>
          </button>
          <button
            type="button"
            className="btn btn--ghost"
            onClick={onOpenSettings}
          >
            <SettingsIcon size={17} />
            <span>Réglages</span>
          </button>
        </div>
      </header>

      <main id="main-content" className="home-main">
        {featuredRoute && filter !== "historique" && (
          <section className="hero-banner" aria-label="Parcours à la une">
            <div className="hero-media">
              {featuredThumb ? (
                <img
                  src={featuredThumb}
                  alt=""
                  className="hero-image"
                />
              ) : (
                <div className="hero-artwork" aria-hidden="true">
                  <svg
                    viewBox="0 0 1200 420"
                    preserveAspectRatio="none"
                    className="hero-artwork-svg"
                  >
                    <path
                      d="M0 310 L170 185 L340 245 L560 95 L790 215 L1010 125 L1200 190 L1200 420 L0 420 Z"
                      fill="#1E252C"
                    />
                    <path
                      d="M0 365 L240 250 L470 300 L720 175 L960 270 L1200 225 L1200 420 L0 420 Z"
                      fill="#171C21"
                    />
                  </svg>
                </div>
              )}
              <div className="hero-scrim" aria-hidden="true" />
            </div>

            <div className="hero-content">
              <div className="hero-header-row">
                <div className="hero-title-block">
                  <h1 className="hero-title">{featuredRoute.name}</h1>
                  <p className="hero-location">
                    {formatRouteLocation(
                      featuredRoute.region,
                      featuredRoute.country
                    )}
                  </p>
                </div>

                <div className="hero-tags">
                  <span className="tag-chip tag-chip--dark">
                    {formatDifficultyLabel(featuredRoute.difficulty)}
                  </span>
                  <span className="tag-chip tag-chip--dark">
                    <RoadIcon size={14} />
                    {formatVisualModeLabel(featuredRoute.visualMode)}
                  </span>
                </div>
              </div>

              <div className="hero-bottom-row">
                <div className="hero-stats-and-cta">
                  <dl className="hero-stats">
                    <div className="hero-stat-item">
                      <dt>Distance</dt>
                      <dd className="tabular">
                        {formatDistanceKm(featuredRoute.distanceM)} km
                      </dd>
                    </div>
                    <div className="hero-stat-item">
                      <dt>Dénivelé</dt>
                      <dd className="tabular">
                        +{formatElevation(featuredRoute.elevationGainM)}
                      </dd>
                    </div>
                    <div className="hero-stat-item">
                      <dt>Pente max</dt>
                      <dd className="tabular">
                        {formatGrade(featuredRoute.maxGradePct)}
                      </dd>
                    </div>
                    <div className="hero-stat-item">
                      <dt>Durée</dt>
                      <dd className="tabular">
                        {formatMinutesEstimate(featuredRoute.estimatedMinutes)}
                      </dd>
                    </div>
                  </dl>

                  <div className="hero-cta-row">
                    <button
                      type="button"
                      className="btn btn--primary btn--large"
                      onClick={() => onSelectRoute(featuredRoute)}
                    >
                      <PlayIcon size={18} />
                      <span>Démarrer la sortie</span>
                    </button>

                    {featuredRoute.bestTimeSec !== null && (
                      <span className="hero-best-badge tabular">
                        <TrophyIcon size={16} />
                        Record {formatDuration(featuredRoute.bestTimeSec)}
                      </span>
                    )}
                  </div>
                </div>

                <div className="hero-sparkline">
                  <ElevationProfile
                    variant="card"
                    points={featuredRoute.profilePreview}
                    totalDistanceM={featuredRoute.distanceM}
                  />
                </div>
              </div>
            </div>
          </section>
        )}

        {(!featuredRoute || filter === "historique") && (
          <div className="page-intro">
            <h1 className="page-title">
              {filter === "historique"
                ? `Historique de ${riderName || "vos sorties"}`
                : "Vos parcours"}
            </h1>
          </div>
        )}

        <nav className="filter-bar" aria-label="Filtres des parcours">
          {FILTERS.map((item) => {
            const count =
              item.id === "historique"
                ? history.length
                : item.id === "favoris"
                  ? routes.filter((r) => r.favorite).length
                  : item.id === "tous"
                    ? routes.length
                    : routes.filter((r) => r.difficulty === item.id).length;

            return (
              <button
                key={item.id}
                type="button"
                className={`filter-pill ${
                  filter === item.id ? "filter-pill--active" : ""
                }`}
                aria-pressed={filter === item.id}
                onClick={() => setFilter(item.id)}
              >
                <span>{item.label}</span>
                <span className="filter-pill-count tabular">{count}</span>
              </button>
            );
          })}
        </nav>

        {loading ? (
          <div className="empty-panel">
            <progress aria-label="Chargement des parcours" />
            <p>Chargement de votre bibliothèque de parcours…</p>
          </div>
        ) : filter === "historique" ? (
          history.length === 0 ? (
            <div className="empty-panel">
              <MountainIcon size={32} />
              <h2>Aucune sortie enregistrée</h2>
              <p>
                Vos sorties terminées apparaîtront ici avec vos statistiques complètes et vos records personnels.
              </p>
              <button
                type="button"
                className="btn btn--primary"
                onClick={() => setFilter("tous")}
              >
                Choisir un parcours
              </button>
            </div>
          ) : (
            <ul className="history-list">
              {history.map((record) => (
                <li key={record.id}>
                  <button
                    type="button"
                    className="history-row"
                    onClick={() => onSelectHistory(record)}
                  >
                    <div className="history-row-title-col">
                      <span className="history-route-name">
                        {record.routeName}
                      </span>
                      <span className="history-date">
                        {formatDateFr(record.startedAtIso)}
                      </span>
                    </div>

                    <div className="history-row-metrics">
                      <span className="history-metric tabular">
                        {formatDuration(record.durationSec)}
                      </span>
                      <span className="history-metric tabular">
                        {formatDistanceKm(record.distanceM)} km
                      </span>
                      <span className="history-metric tabular">
                        {formatSpeed(record.avgSpeedKmh)} km/h
                      </span>
                      <span className="history-metric tabular">
                        {Math.round(record.avgPowerW)} W
                      </span>
                      <span className="history-metric tabular">
                        {record.avgHrBpm !== null
                          ? `${Math.round(record.avgHrBpm)} bpm`
                          : "--"}
                      </span>
                    </div>

                    {record.isPersonalBest && (
                      <span className="tag-chip tag-chip--gold">
                        <TrophyIcon size={14} />
                        Record
                      </span>
                    )}
                  </button>
                </li>
              ))}
            </ul>
          )
        ) : filteredRoutes.length === 0 ? (
          <div className="empty-panel">
            <MountainIcon size={32} />
            <h2>
              {routes.length === 0
                ? "Aucun parcours installé"
                : "Aucun parcours dans cette catégorie"}
            </h2>
            <p>
              {routes.length === 0
                ? "Installez un parcours vidéo HD depuis le catalogue gratuit pour commencer."
                : "Essayez un autre filtre ou ajoutez de nouveaux parcours."}
            </p>
            <button
              type="button"
              className="btn btn--primary"
              onClick={onOpenCatalog}
            >
              <PlusIcon size={17} />
              <span>Ajouter des parcours</span>
            </button>
          </div>
        ) : (
          <ul className="route-grid">
            {filteredRoutes.map((route) => {
              const thumbUrl = resolveMediaUrl(route.thumbnailUrl);
              return (
                <li key={route.id} className="route-card">
                  <div className="route-card-top">
                    {thumbUrl && (
                      <img
                        src={thumbUrl}
                        alt=""
                        className="route-card-bg-img"
                        loading="lazy"
                      />
                    )}
                    <div className="route-card-profile-wrap">
                      <ElevationProfile
                        variant="card"
                        points={route.profilePreview}
                        totalDistanceM={route.distanceM}
                      />
                    </div>
                    <div className="route-card-top-badges">
                      <span className="tag-chip tag-chip--dark">
                        {formatVisualModeLabel(route.visualMode)}
                      </span>
                      <button
                        type="button"
                        className={`fav-btn ${
                          route.favorite ? "fav-btn--active" : ""
                        }`}
                        aria-pressed={route.favorite}
                        aria-label={
                          route.favorite
                            ? `Retirer ${route.name} des favoris`
                            : `Ajouter ${route.name} aux favoris`
                        }
                        onClick={() => onToggleFavorite(route)}
                      >
                        <StarIcon size={17} filled={route.favorite} />
                      </button>
                    </div>
                  </div>

                  <button
                    type="button"
                    className="route-card-body"
                    onClick={() => onSelectRoute(route)}
                  >
                    <div className="route-card-head">
                      <h2 className="route-card-title">{route.name}</h2>
                      <p className="route-card-region">
                        {formatRouteLocation(route.region, route.country)}
                      </p>
                    </div>

                    <dl className="route-card-metrics">
                      <div>
                        <dt>Distance</dt>
                        <dd className="tabular">
                          {formatDistanceKm(route.distanceM)} km
                        </dd>
                      </div>
                      <div>
                        <dt>D+</dt>
                        <dd className="tabular">
                          +{formatElevation(route.elevationGainM)}
                        </dd>
                      </div>
                      <div>
                        <dt>Pente max</dt>
                        <dd className="tabular">
                          {formatGrade(route.maxGradePct)}
                        </dd>
                      </div>
                      <div>
                        <dt>Durée</dt>
                        <dd className="tabular">
                          {formatMinutesEstimate(route.estimatedMinutes)}
                        </dd>
                      </div>
                    </dl>

                    <div className="route-card-footer">
                      <span className="route-difficulty-label">
                        {formatDifficultyLabel(route.difficulty)}
                      </span>
                      {route.bestTimeSec !== null ? (
                        <span className="route-best-time tabular">
                          <TrophyIcon size={14} />
                          {formatDuration(route.bestTimeSec)}
                        </span>
                      ) : (
                        <span className="route-unridden">Nouveau parcours</span>
                      )}
                    </div>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </main>
    </div>
  );
}
