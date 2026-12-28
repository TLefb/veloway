import { useId, useMemo, useState } from "react";
import { resolveMediaUrl } from "../api/client";
import { ElevationProfile } from "../components/ElevationProfile";
import {
  CloseIcon,
  MountainIcon,
  PlayIcon,
  PlusIcon,
  RoadIcon,
  SearchIcon,
  SettingsIcon,
  ShuffleIcon,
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
  formatTotalHoursMinutes,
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

type TerritoryFilter = "all" | "france" | "europe";

const FILTERS: { id: HomeFilter; label: string }[] = [
  { id: "tous", label: "Tous" },
  { id: "plat", label: "Plat" },
  { id: "vallonne", label: "Vallonné" },
  { id: "montagne", label: "Montagne" },
  { id: "favoris", label: "Favoris" },
  { id: "historique", label: "Historique" },
];

const TERRITORY_FILTERS: { id: TerritoryFilter; label: string }[] = [
  { id: "all", label: "Partout" },
  { id: "france", label: "France" },
  { id: "europe", label: "Europe" },
];

function isFrenchRoute(route: RouteSummary): boolean {
  const country = route.country.trim().toLowerCase();
  return country === "france" || country === "fr";
}

function normalizeSearchText(value: string): string {
  return value
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .trim();
}

function getDayOfYear(date: Date): number {
  const start = new Date(date.getFullYear(), 0, 0);
  const diff = date.getTime() - start.getTime();
  return Math.floor(diff / 86_400_000);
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
  const searchInputId = useId();
  const [filter, setFilter] = useState<HomeFilter>("tous");
  const [territory, setTerritory] = useState<TerritoryFilter>("all");
  const [searchQuery, setSearchQuery] = useState("");

  const sortedRoutes = useMemo(
    () => [...routes].sort(compareRoutes),
    [routes]
  );

  const heroSelection = useMemo(() => {
    const activeResume = sortedRoutes.find(
      (route) => route.resumeDistanceM !== null && route.resumeDistanceM >= 300
    );
    if (activeResume) {
      return { route: activeResume, kind: "resume" as const };
    }
    if (sortedRoutes.length === 0) {
      return null;
    }
    const frenchRoutes = sortedRoutes.filter(isFrenchRoute);
    const favoriteRoutes = sortedRoutes.filter((route) => route.favorite);
    const pool =
      frenchRoutes.length > 0
        ? frenchRoutes
        : favoriteRoutes.length > 0
          ? favoriteRoutes
          : sortedRoutes;
    const stablePool = [...pool].sort((a, b) => a.id.localeCompare(b.id));
    const idx = getDayOfYear(new Date()) % stablePool.length;
    const picked = stablePool[idx] ?? sortedRoutes[0] ?? null;
    return picked ? { route: picked, kind: "daily" as const } : null;
  }, [sortedRoutes]);

  const featuredRoute = heroSelection?.route ?? null;
  const heroIsResume = heroSelection?.kind === "resume";

  const territoryCounts = useMemo(() => {
    const france = sortedRoutes.filter(isFrenchRoute).length;
    return {
      all: sortedRoutes.length,
      france,
      europe: sortedRoutes.length - france,
    };
  }, [sortedRoutes]);

  const searchTokens = useMemo(() => {
    const normalized = normalizeSearchText(searchQuery);
    return normalized ? normalized.split(/\s+/).filter(Boolean) : [];
  }, [searchQuery]);

  const filteredRoutes = useMemo(() => {
    if (filter === "historique") {
      return [];
    }

    return sortedRoutes.filter((route) => {
      if (filter === "plat" && route.difficulty !== "plat") {
        return false;
      }
      if (filter === "vallonne" && route.difficulty !== "vallonne") {
        return false;
      }
      if (filter === "montagne" && route.difficulty !== "montagne") {
        return false;
      }
      if (filter === "favoris" && !route.favorite) {
        return false;
      }
      if (territory === "france" && !isFrenchRoute(route)) {
        return false;
      }
      if (territory === "europe" && isFrenchRoute(route)) {
        return false;
      }
      if (searchTokens.length > 0) {
        const haystack = normalizeSearchText(
          `${route.name} ${route.region} ${route.country}`
        );
        if (!searchTokens.every((token) => haystack.includes(token))) {
          return false;
        }
      }
      return true;
    });
  }, [sortedRoutes, filter, territory, searchTokens]);

  const featuredThumb = featuredRoute
    ? resolveMediaUrl(featuredRoute.thumbnailUrl)
    : null;

  const historyTotals = useMemo(() => {
    let totalDistanceM = 0;
    let totalElevationM = 0;
    let totalDurationSec = 0;
    let totalKilojoules = 0;
    for (const item of history) {
      totalDistanceM += item.distanceM;
      totalElevationM += item.elevationGainM;
      totalDurationSec += item.durationSec;
      totalKilojoules += item.kilojoules ?? 0;
    }
    return {
      count: history.length,
      totalDistanceM,
      totalElevationM,
      totalDurationSec,
      totalKilojoules,
    };
  }, [history]);

  const hasActiveSubfilter =
    territory !== "all" || searchQuery.trim().length > 0 || filter !== "tous";

  const handleRandomRoute = () => {
    const pool = filteredRoutes.length > 0 ? filteredRoutes : sortedRoutes;
    if (pool.length === 0) {
      return;
    }
    const chosen = pool[Math.floor(Math.random() * pool.length)];
    if (chosen) {
      onSelectRoute(chosen);
    }
  };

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
                  {heroIsResume && featuredRoute.resumeDistanceM !== null ? (
                    <span className="tag-chip tag-chip--gold tabular">
                      Sortie en cours · km{" "}
                      {formatDistanceKm(featuredRoute.resumeDistanceM, 1)}
                    </span>
                  ) : (
                    <span className="tag-chip tag-chip--gold">
                      Parcours du jour
                    </span>
                  )}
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
                      <span>
                        {heroIsResume
                          ? "Reprendre la sortie"
                          : "Démarrer la sortie"}
                      </span>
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

        <div className="home-filter-stack">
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

          {filter !== "historique" && routes.length > 0 && (
            <div className="home-subfilters">
              <div
                className="territory-filter-group"
                role="group"
                aria-label="Filtrer par territoire"
              >
                {TERRITORY_FILTERS.map((item) => {
                  const count = territoryCounts[item.id];
                  return (
                    <button
                      key={item.id}
                      type="button"
                      className={`filter-pill filter-pill--compact ${
                        territory === item.id ? "filter-pill--active" : ""
                      }`}
                      aria-pressed={territory === item.id}
                      onClick={() => setTerritory(item.id)}
                    >
                      <span>{item.label}</span>
                      <span className="filter-pill-count tabular">{count}</span>
                    </button>
                  );
                })}
              </div>

              <div className="home-subfilters-right">
                <div className="search-field search-field--home">
                  <SearchIcon size={17} className="search-field-icon" />
                  <label htmlFor={searchInputId} className="visually-hidden">
                    Rechercher parmi vos parcours
                  </label>
                  <input
                    id={searchInputId}
                    type="search"
                    className="search-field-input"
                    value={searchQuery}
                    onChange={(event) => setSearchQuery(event.target.value)}
                    placeholder="Rechercher un col, une région…"
                    autoComplete="off"
                  />
                  {searchQuery && (
                    <button
                      type="button"
                      className="search-field-clear"
                      onClick={() => setSearchQuery("")}
                      aria-label="Effacer la recherche"
                    >
                      <CloseIcon size={15} />
                    </button>
                  )}
                </div>

                <button
                  type="button"
                  className="btn btn--secondary btn--discover"
                  disabled={sortedRoutes.length === 0}
                  onClick={handleRandomRoute}
                  title="Découvrir un parcours au hasard"
                >
                  <ShuffleIcon size={16} />
                  <span>Au hasard</span>
                </button>
              </div>
            </div>
          )}
        </div>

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
            <div className="history-view">
              <section
                className="history-dashboard"
                aria-label="Tableau de bord personnel"
              >
                <h2 className="history-dashboard-title">
                  Tableau de bord personnel
                </h2>
                <dl className="history-dashboard-grid">
                  <div className="history-dashboard-cell">
                    <dt>Sorties</dt>
                    <dd className="tabular">{historyTotals.count}</dd>
                  </div>
                  <div className="history-dashboard-cell">
                    <dt>Distance totale</dt>
                    <dd className="tabular">
                      {formatDistanceKm(historyTotals.totalDistanceM, 1)} km
                    </dd>
                  </div>
                  <div className="history-dashboard-cell">
                    <dt>Dénivelé cumulé</dt>
                    <dd className="tabular">
                      +{formatElevation(historyTotals.totalElevationM)}
                    </dd>
                  </div>
                  <div className="history-dashboard-cell">
                    <dt>Temps total</dt>
                    <dd className="tabular">
                      {formatTotalHoursMinutes(historyTotals.totalDurationSec)}
                    </dd>
                  </div>
                  <div className="history-dashboard-cell">
                    <dt>Énergie cumulée</dt>
                    <dd className="tabular">
                      {Math.round(historyTotals.totalKilojoules).toLocaleString(
                        "fr-FR"
                      )}{" "}
                      kJ
                    </dd>
                  </div>
                </dl>
              </section>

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

                      <div className="history-row-badges">
                        {record.workoutName && (
                          <span className="tag-chip">{record.workoutName}</span>
                        )}
                        {record.isPersonalBest && (
                          <span className="tag-chip tag-chip--gold">
                            <TrophyIcon size={14} />
                            Record
                          </span>
                        )}
                      </div>
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          )
        ) : filteredRoutes.length === 0 ? (
          <div className="empty-panel">
            <MountainIcon size={32} />
            <h2>
              {routes.length === 0
                ? "Aucun parcours installé"
                : "Aucun parcours dans cette sélection"}
            </h2>
            <p>
              {routes.length === 0
                ? "Installez un parcours vidéo HD depuis le catalogue gratuit pour commencer."
                : "Essayez un autre filtre ou ajoutez de nouveaux parcours depuis le catalogue."}
            </p>
            <div className="empty-panel-actions">
              {routes.length > 0 && hasActiveSubfilter && (
                <button
                  type="button"
                  className="btn btn--secondary"
                  onClick={() => {
                    setFilter("tous");
                    setTerritory("all");
                    setSearchQuery("");
                  }}
                >
                  Afficher tous les parcours
                </button>
              )}
              <button
                type="button"
                className="btn btn--primary"
                onClick={onOpenCatalog}
              >
                <PlusIcon size={17} />
                <span>Ajouter des parcours</span>
              </button>
            </div>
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
                      <div className="route-card-top-left">
                        <span className="tag-chip tag-chip--dark">
                          {formatVisualModeLabel(route.visualMode)}
                        </span>
                        {route.resumeDistanceM !== null &&
                          route.resumeDistanceM >= 300 && (
                            <span className="tag-chip tag-chip--gold tabular">
                              Reprendre km {formatDistanceKm(route.resumeDistanceM, 1)}
                            </span>
                          )}
                      </div>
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
