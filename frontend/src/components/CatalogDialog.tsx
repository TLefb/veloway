import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { velowayApi } from "../api/client";
import { useModalDialog } from "../hooks/useModalDialog";
import type { CatalogEntry, DownloadProgress, RouteSummary } from "../types";
import {
  formatDifficultyLabel,
  formatDistanceKm,
  formatElevation,
  formatRouteLocation,
} from "../utils/format";
import { CheckIcon, CloseIcon, CopyIcon, SearchIcon } from "./Icons";

interface CatalogDialogProps {
  open: boolean;
  downloads: Record<string, DownloadProgress>;
  onClose: () => void;
  onRouteAdded: (route: RouteSummary) => void;
}

type CatalogTab = "catalog" | "add-video";

type CatalogFilter =
  | "tous"
  | "france"
  | "streaming"
  | "montagne"
  | "local";

const CATALOG_FILTERS: { id: CatalogFilter; label: string }[] = [
  { id: "tous", label: "Tous" },
  { id: "france", label: "France" },
  { id: "streaming", label: "Streaming HD" },
  { id: "montagne", label: "Montagne" },
  { id: "local", label: "Téléchargement local" },
];

interface GuideSnippet {
  id: string;
  title: string;
  badge?: string;
  featured?: boolean;
  description: string;
  copyLabel: string;
  text: string;
}

const GUIDE_SNIPPETS: GuideSnippet[] = [
  {
    id: "antigravity-prompt",
    title: "Demander à Antigravity",
    badge: "Recommandé",
    featured: true,
    description:
      "Ajoutez n'importe quel col mythique (Alpe d'Huez, Mont Ventoux, Col du Galibier, Col du Tourmalet…) en une phrase. Antigravity trouve une vraie vidéo cyclisme HD stabilisée et la synchronise sur le dénivelé réel.",
    copyLabel: "Copier l'exemple de demande pour Antigravity",
    text: "Ajoute le col du Tourmalet dans Veloway",
  },
  {
    id: "cli-from-youtube",
    title: "Depuis une vidéo YouTube POV + trace GPX",
    description:
      "Télécharge une vidéo cyclisme POV en 1080p H.264 et synchronise automatiquement chaque seconde de film avec la pente lissée du GPX.",
    copyLabel: "Copier la commande veloway-cli from-youtube",
    text: 'veloway-cli from-youtube --url "https://www.youtube.com/watch?v=..." --gpx "col-du-tourmalet.gpx" --name "Col du Tourmalet" --region "Hautes-Pyrénées" --country "FR"',
  },
  {
    id: "cli-import-rlv",
    title: "Depuis un dossier RLV local",
    description:
      "Importe un parcours filmé déjà sur votre ordinateur (MP4 + GPX ou EPM) avec conversion H.264 matérielle optionnelle.",
    copyLabel: "Copier la commande veloway-cli import-rlv",
    text: 'veloway-cli import-rlv --dir "./alpe-dhuez-rlv" --name "Alpe d\'Huez" --region "Isère" --country "FR" --transcode-h264',
  },
];

function normalizeSearchText(value: string): string {
  return value
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .trim();
}

function isYouTubeEntry(entry: CatalogEntry): boolean {
  const codec = entry.codec.toLowerCase();
  const size = entry.sizeLabel.toLowerCase();
  const source = entry.sourceName.toLowerCase();
  return (
    codec.includes("youtube") ||
    size.includes("youtube") ||
    source.includes("youtube")
  );
}

function isStreamingEntry(entry: CatalogEntry): boolean {
  const codec = entry.codec.toLowerCase();
  const size = entry.sizeLabel.toLowerCase();
  return (
    codec.includes("streaming") ||
    size.includes("streaming") ||
    isYouTubeEntry(entry)
  );
}

function isFranceEntry(entry: CatalogEntry): boolean {
  const country = entry.country.trim().toLowerCase();
  return country === "france" || country === "fr";
}

function matchesCatalogFilter(
  entry: CatalogEntry,
  filter: CatalogFilter
): boolean {
  switch (filter) {
    case "tous":
      return true;
    case "streaming":
      return isStreamingEntry(entry);
    case "france":
      return isFranceEntry(entry);
    case "montagne":
      return entry.difficulty === "montagne";
    case "local":
      return !isStreamingEntry(entry);
  }
}

function matchesCatalogSearch(entry: CatalogEntry, tokens: string[]): boolean {
  if (tokens.length === 0) {
    return true;
  }
  const haystack = normalizeSearchText(
    `${entry.name} ${entry.region} ${entry.country} ${entry.sourceName}`
  );
  return tokens.every((token) => haystack.includes(token));
}

function formatCatalogSizeLabel(entry: CatalogEntry): string {
  if (isYouTubeEntry(entry)) {
    const lower = entry.sizeLabel.toLowerCase();
    if (
      lower.includes("2 s") ||
      lower.includes("0 go") ||
      lower.includes("instantan")
    ) {
      return entry.sizeLabel;
    }
    return "~2 s · 0 Go";
  }
  return entry.sizeLabel;
}

interface CopyState {
  status: "copied" | "failed";
  message: string;
}

export function CatalogDialog({
  open,
  downloads,
  onClose,
  onRouteAdded,
}: CatalogDialogProps) {
  const { dialogRef, dialogProps } = useModalDialog({ open, onClose });
  const titleId = useId();
  const catalogTabId = useId();
  const addVideoTabId = useId();
  const searchInputId = useId();

  const catalogTabRef = useRef<HTMLButtonElement | null>(null);
  const addVideoTabRef = useRef<HTMLButtonElement | null>(null);
  const copyTimersRef = useRef<Record<string, number>>({});
  const lastAnnouncementRef = useRef<string>("");

  const [activeTab, setActiveTab] = useState<CatalogTab>("catalog");
  const [catalogFilter, setCatalogFilter] = useState<CatalogFilter>("tous");
  const [searchQuery, setSearchQuery] = useState("");
  const [entries, setEntries] = useState<CatalogEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [installingIds, setInstallingIds] = useState<Record<string, boolean>>({});
  const [copyStates, setCopyStates] = useState<Record<string, CopyState>>({});

  useEffect(() => {
    const timers = copyTimersRef.current;
    return () => {
      Object.values(timers).forEach((timerId) => window.clearTimeout(timerId));
    };
  }, []);

  useEffect(() => {
    if (!open) {
      return;
    }
    let cancelled = false;
    setLoading(true);
    setErrorMsg(null);
    setCatalogFilter("tous");
    setSearchQuery("");

    velowayApi
      .fetchCatalog()
      .then((list) => {
        if (!cancelled) {
          setEntries(list);
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setErrorMsg(
            err instanceof Error
              ? err.message
              : "Impossible de charger le catalogue."
          );
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [open]);

  const searchTokens = useMemo(() => {
    const normalized = normalizeSearchText(searchQuery);
    return normalized ? normalized.split(/\s+/).filter(Boolean) : [];
  }, [searchQuery]);

  const filteredEntries = useMemo(
    () =>
      entries.filter(
        (entry) =>
          matchesCatalogFilter(entry, catalogFilter) &&
          matchesCatalogSearch(entry, searchTokens)
      ),
    [entries, catalogFilter, searchTokens]
  );

  const handleTabKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (
      event.key === "ArrowRight" ||
      event.key === "ArrowLeft" ||
      event.key === "Home" ||
      event.key === "End"
    ) {
      event.preventDefault();
      const next: CatalogTab =
        event.key === "Home"
          ? "catalog"
          : event.key === "End"
            ? "add-video"
            : activeTab === "catalog"
              ? "add-video"
              : "catalog";
      setActiveTab(next);
      if (next === "catalog") {
        catalogTabRef.current?.focus();
      } else {
        addVideoTabRef.current?.focus();
      }
    }
  };

  const handleInstall = async (entry: CatalogEntry) => {
    setInstallingIds((prev) => ({ ...prev, [entry.id]: true }));
    setErrorMsg(null);
    try {
      const created = await velowayApi.installCatalogRoute(entry.id);
      setEntries((prev) =>
        prev.map((item) =>
          item.id === entry.id ? { ...item, installed: true } : item
        )
      );
      onRouteAdded(created);
    } catch (err: unknown) {
      setErrorMsg(
        err instanceof Error
          ? err.message
          : "Échec du téléchargement du parcours."
      );
    } finally {
      setInstallingIds((prev) => ({ ...prev, [entry.id]: false }));
    }
  };

  const handleCopySnippet = async (snippetId: string, text: string) => {
    const existingTimer = copyTimersRef.current[snippetId];
    if (existingTimer !== undefined) {
      window.clearTimeout(existingTimer);
    }

    let ok = false;
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        await navigator.clipboard.writeText(text);
        ok = true;
      }
    } catch {
      ok = false;
    }

    let message = ok ? "Copié" : "Copie impossible";
    if (message === lastAnnouncementRef.current) {
      message += "\u00A0";
    }
    lastAnnouncementRef.current = message;

    setCopyStates((prev) => ({
      ...prev,
      [snippetId]: { status: ok ? "copied" : "failed", message },
    }));

    copyTimersRef.current[snippetId] = window.setTimeout(() => {
      setCopyStates((prev) => {
        const next = { ...prev };
        delete next[snippetId];
        return next;
      });
      delete copyTimersRef.current[snippetId];
    }, 2000);
  };

  const getCodecBadge = (entry: CatalogEntry) => {
    const normalized = entry.codec.toLowerCase();
    if (normalized.includes("youtube") || isYouTubeEntry(entry)) {
      return { label: "Vidéo HD · YouTube", tone: "codec-badge--youtube" };
    }
    if (normalized.includes("streaming")) {
      return { label: "H.264 Direct", tone: "codec-badge--optimal" };
    }
    if (normalized.includes("av1")) {
      return { label: "AV1 · Archive", tone: "codec-badge--warn" };
    }
    if (normalized.includes("264") || normalized.includes("avc")) {
      return { label: "H.264 · Archive", tone: "codec-badge--neutral" };
    }
    return { label: entry.codec || "Vidéo HD", tone: "codec-badge--neutral" };
  };

  return (
    <dialog
      ref={dialogRef}
      className="modal-dialog modal-dialog--catalog"
      aria-labelledby={titleId}
      {...dialogProps}
    >
      <div className="modal-shell">
        <div className="modal-header">
          <div>
            <h1 id={titleId} className="modal-title">
              Ajouter des parcours
            </h1>
            <p className="modal-subtitle">
              Parcours vidéo HD gratuits en streaming direct, YouTube HD ou archive locale.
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

        <div
          role="tablist"
          aria-label="Sources de parcours"
          className="modal-tablist"
          onKeyDown={handleTabKeyDown}
        >
          <button
            ref={catalogTabRef}
            id={catalogTabId}
            type="button"
            role="tab"
            aria-selected={activeTab === "catalog"}
            tabIndex={activeTab === "catalog" ? 0 : -1}
            className="modal-tab"
            onClick={() => setActiveTab("catalog")}
            autoFocus
          >
            Catalogue gratuit
          </button>
          <button
            ref={addVideoTabRef}
            id={addVideoTabId}
            type="button"
            role="tab"
            aria-selected={activeTab === "add-video"}
            tabIndex={activeTab === "add-video" ? 0 : -1}
            className="modal-tab"
            onClick={() => setActiveTab("add-video")}
          >
            Ajouter une vidéo
          </button>
        </div>

        <div className="modal-body modal-body--scroll">
          <div
            role="tabpanel"
            aria-labelledby={catalogTabId}
            hidden={activeTab !== "catalog"}
          >
            <div className="tabpanel-inner">
              {errorMsg && (
                <div role="alert" className="inline-alert">
                  {errorMsg}
                </div>
              )}

              {loading ? (
                <div className="empty-state">
                  <progress aria-label="Chargement du catalogue" />
                  <p>Chargement du catalogue gratuit…</p>
                </div>
              ) : entries.length === 0 ? (
                <div className="empty-state">
                  <p>Aucun parcours disponible dans le catalogue pour le moment.</p>
                </div>
              ) : (
                <>
                  <div className="catalog-controls">
                    <div className="search-field">
                      <SearchIcon size={17} className="search-field-icon" />
                      <label htmlFor={searchInputId} className="visually-hidden">
                        Rechercher un col, une région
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

                    <div
                      className="catalog-filter-bar"
                      role="group"
                      aria-label="Filtrer le catalogue vidéo"
                    >
                      {CATALOG_FILTERS.map((item) => {
                        const count = entries.filter((entry) =>
                          matchesCatalogFilter(entry, item.id)
                        ).length;
                        return (
                          <button
                            key={item.id}
                            type="button"
                            className={`filter-pill filter-pill--compact ${
                              item.id === "france" && catalogFilter !== "france"
                                ? "filter-pill--accent-hint"
                                : ""
                            } ${
                              catalogFilter === item.id
                                ? "filter-pill--active"
                                : ""
                            }`}
                            aria-pressed={catalogFilter === item.id}
                            onClick={() => setCatalogFilter(item.id)}
                          >
                            <span>{item.label}</span>
                            <span className="filter-pill-count tabular">
                              ({count})
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  {filteredEntries.length === 0 ? (
                    <div className="empty-state">
                      <p>Aucun parcours ne correspond à cette recherche.</p>
                      <button
                        type="button"
                        className="btn btn--secondary btn--compact"
                        onClick={() => {
                          setCatalogFilter("tous");
                          setSearchQuery("");
                        }}
                      >
                        Afficher tous les parcours
                      </button>
                    </div>
                  ) : (
                    <ul className="catalog-list">
                      {filteredEntries.map((entry) => {
                        const progress = downloads[entry.id];
                        const isBusy =
                          installingIds[entry.id] ||
                          progress?.status === "downloading" ||
                          progress?.status === "extracting";
                        const isInstalled =
                          entry.installed || progress?.status === "ready";
                        const codecInfo = getCodecBadge(entry);

                        return (
                          <li key={entry.id} className="catalog-row">
                            <div className="catalog-row-main">
                              <div className="catalog-row-title-line">
                                <h2 className="catalog-row-title">
                                  {entry.name}
                                </h2>
                                <span
                                  className={`codec-badge ${codecInfo.tone}`}
                                >
                                  {codecInfo.label}
                                </span>
                              </div>
                              <p className="catalog-row-region">
                                {formatRouteLocation(
                                  entry.region,
                                  entry.country
                                )}{" "}
                                — {entry.sourceName}
                              </p>
                              <div className="catalog-row-stats">
                                <span className="tabular">
                                  {formatDistanceKm(entry.distanceM)} km
                                </span>
                                <span className="tabular">
                                  +{formatElevation(entry.elevationGainM)}
                                </span>
                                <span>
                                  {formatDifficultyLabel(entry.difficulty)}
                                </span>
                                <span className="tabular">
                                  {formatCatalogSizeLabel(entry)}
                                </span>
                              </div>

                              {progress && progress.status !== "ready" && (
                                <div className="catalog-progress">
                                  <progress
                                    value={progress.progressPct}
                                    max={100}
                                    aria-label={`Progression pour ${entry.name}`}
                                  />
                                  <span className="catalog-progress-text tabular">
                                    {progress.message ||
                                      `${Math.round(progress.progressPct)} %`}
                                  </span>
                                </div>
                              )}
                            </div>

                            <div className="catalog-row-action">
                              {isInstalled ? (
                                <span className="installed-pill">
                                  <CheckIcon size={15} />
                                  Installé
                                </span>
                              ) : (
                                <button
                                  type="button"
                                  className="btn btn--primary"
                                  disabled={isBusy}
                                  onClick={() => void handleInstall(entry)}
                                >
                                  {isBusy ? "Installation…" : "Installer"}
                                </button>
                              )}
                            </div>
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </>
              )}
            </div>
          </div>

          <div
            role="tabpanel"
            aria-labelledby={addVideoTabId}
            hidden={activeTab !== "add-video"}
          >
            <div className="tabpanel-inner">
              <div className="video-guide">
                {GUIDE_SNIPPETS.map((snippet) => {
                  const copyState = copyStates[snippet.id];
                  const isCopied = copyState?.status === "copied";
                  const isFailed = copyState?.status === "failed";

                  return (
                    <section
                      key={snippet.id}
                      className={`guide-card ${
                        snippet.featured ? "guide-card--featured" : ""
                      }`}
                    >
                      <div className="guide-card-header">
                        <h2 className="guide-card-title">{snippet.title}</h2>
                        {snippet.badge && (
                          <span className="tag-chip tag-chip--gold">
                            {snippet.badge}
                          </span>
                        )}
                      </div>
                      <p className="guide-card-desc">{snippet.description}</p>
                      <div className="code-snippet-box">
                        <pre className="code-snippet-pre" tabIndex={0}>
                          <code>{snippet.text}</code>
                        </pre>
                        <span className="copy-control">
                          <button
                            type="button"
                            className="copy-btn"
                            aria-label={snippet.copyLabel}
                            title={snippet.copyLabel}
                            data-copied={isCopied ? "" : undefined}
                            data-failed={isFailed ? "" : undefined}
                            onClick={() =>
                              void handleCopySnippet(snippet.id, snippet.text)
                            }
                          >
                            {isCopied ? (
                              <CheckIcon size={16} />
                            ) : (
                              <CopyIcon size={16} />
                            )}
                          </button>
                          <span
                            className={`copy-status-tip ${
                              copyState ? "copy-status-tip--visible" : ""
                            }`}
                            role="status"
                          >
                            {copyState?.message ?? ""}
                          </span>
                        </span>
                      </div>
                    </section>
                  );
                })}

                <p className="guide-footnote">
                  Chaque parcours vidéo ajouté apparaît automatiquement sur
                  l'écran d'accueil de Veloway sans redémarrage.
                </p>
              </div>
            </div>
          </div>
        </div>
      </div>
    </dialog>
  );
}
