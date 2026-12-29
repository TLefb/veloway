import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type DragEvent,
  type KeyboardEvent,
} from "react";
import { velowayApi } from "../api/client";
import { useModalDialog } from "../hooks/useModalDialog";
import type {
  CatalogEntry,
  DownloadProgress,
  RouteSummary,
  WorkoutPreset,
} from "../types";
import { extractErrorMessage } from "../utils/errors";
import {
  formatDifficultyLabel,
  formatDistanceKm,
  formatElevation,
  formatMinutesEstimate,
  formatRouteLocation,
} from "../utils/format";
import {
  CheckIcon,
  CloseIcon,
  CopyIcon,
  SearchIcon,
  UploadIcon,
} from "./Icons";

interface CatalogDialogProps {
  open: boolean;
  downloads: Record<string, DownloadProgress>;
  onClose: () => void;
  onRouteAdded: (route: RouteSummary) => void;
  onWorkoutImported?: (workout: WorkoutPreset) => void;
  onDownloadError?: (catalogId: string, message: string) => void;
  onClearDownload?: (catalogId: string) => void;
}

type CatalogTab = "catalog" | "add-video" | "workouts";

const CATALOG_TABS: CatalogTab[] = ["catalog", "add-video", "workouts"];

type CatalogFilter =
  | "tous"
  | "france"
  | "montagne"
  | "vallonne"
  | "plat";

type MassifFilter =
  | "all"
  | "alpes"
  | "pyrenees"
  | "provence"
  | "vercors"
  | "alsace-jura"
  | "corse-azur"
  | "autres";

const CATALOG_FILTERS: { id: CatalogFilter; label: string }[] = [
  { id: "tous", label: "Tous" },
  { id: "france", label: "France" },
  { id: "montagne", label: "Montagne" },
  { id: "vallonne", label: "Vallonné" },
  { id: "plat", label: "Plat" },
];

const MASSIF_FILTERS: { id: MassifFilter; label: string }[] = [
  { id: "all", label: "Tous massifs" },
  { id: "alpes", label: "Alpes" },
  { id: "pyrenees", label: "Pyrénées" },
  { id: "provence", label: "Provence & Verdon" },
  { id: "vercors", label: "Vercors & Drôme" },
  { id: "alsace-jura", label: "Alsace & Jura" },
  { id: "corse-azur", label: "Corse & Côte d'Azur" },
  { id: "autres", label: "Autres" },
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

function isFranceEntry(entry: CatalogEntry): boolean {
  const country = entry.country.trim().toLowerCase();
  return country === "france" || country === "fr";
}

function classifyFranceMassif(
  entry: CatalogEntry
): Exclude<MassifFilter, "all"> {
  const text = normalizeSearchText(`${entry.region} ${entry.name}`);
  if (/\b(corse|cote d'azur|nice|menton)\b/.test(text)) {
    return "corse-azur";
  }
  const withoutAhp = text.replace(/alpes-de-haute-provence/g, "");
  if (
    /\b(vaucluse|verdon|var|luberon|ventoux|nesque|sainte-croix)\b/.test(
      text
    ) ||
    /\bprovence\b/.test(withoutAhp)
  ) {
    return "provence";
  }
  if (
    /\b(vercors|drome|menglonnais|valdrome|pennes|rousset|menee|grimone|barnave|roanne)\b/.test(
      text
    )
  ) {
    return "vercors";
  }
  if (
    /\b(pyrenees|haute-garonne|ariege|pays basque|ossau|bearn|aure|louron|comminges|neouvielle)\b/.test(
      text
    )
  ) {
    return "pyrenees";
  }
  if (/\b(alsace|haut-rhin|bas-rhin|jura|ain|bugey|colombier)\b/.test(text)) {
    return "alsace-jura";
  }
  if (
    /\b(isere|savoie|haute-savoie|hautes-alpes|alpes-de-haute-provence|alpes-maritimes|ubaye|oisans|maurienne|tarentaise|beaufortain|queyras|ecrins|aravis|mercantour|brianconnais)\b/.test(
      text
    )
  ) {
    return "alpes";
  }
  return "autres";
}

function matchesMassifFilter(
  entry: CatalogEntry,
  massif: MassifFilter
): boolean {
  if (massif === "all") {
    return true;
  }
  return isFranceEntry(entry) && classifyFranceMassif(entry) === massif;
}

function matchesCatalogFilter(
  entry: CatalogEntry,
  filter: CatalogFilter
): boolean {
  switch (filter) {
    case "tous":
      return true;
    case "france":
      return isFranceEntry(entry);
    case "montagne":
      return entry.difficulty === "montagne";
    case "vallonne":
      return entry.difficulty === "vallonne";
    case "plat":
      return entry.difficulty === "plat";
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
  const lower = entry.sizeLabel.toLowerCase();
  if (
    !lower.trim() ||
    lower.includes("streaming") ||
    lower.includes("youtube") ||
    lower.includes("0 go") ||
    lower.includes("2 s")
  ) {
    return "Vidéo locale 1080p";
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
  onWorkoutImported,
  onDownloadError,
  onClearDownload,
}: CatalogDialogProps) {
  const { dialogRef, dialogProps } = useModalDialog({ open, onClose });
  const titleId = useId();
  const catalogTabId = useId();
  const addVideoTabId = useId();
  const workoutsTabId = useId();
  const searchInputId = useId();
  const zwoInputId = useId();

  const catalogTabRef = useRef<HTMLButtonElement | null>(null);
  const addVideoTabRef = useRef<HTMLButtonElement | null>(null);
  const workoutsTabRef = useRef<HTMLButtonElement | null>(null);
  const zwoInputRef = useRef<HTMLInputElement | null>(null);
  const copyTimersRef = useRef<Record<string, number>>({});
  const lastAnnouncementRef = useRef<string>("");
  const activeSessionDownloadsRef = useRef<Set<string>>(new Set());
  const cancelledIdsRef = useRef<Set<string>>(new Set());
  const installAttemptRef = useRef<Record<string, number>>({});

  const [activeTab, setActiveTab] = useState<CatalogTab>("catalog");
  const [catalogFilter, setCatalogFilter] = useState<CatalogFilter>("tous");
  const [massifFilter, setMassifFilter] = useState<MassifFilter>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [entries, setEntries] = useState<CatalogEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [installingIds, setInstallingIds] = useState<Record<string, boolean>>({});
  const [cancelledIds, setCancelledIds] = useState<Record<string, boolean>>({});
  const [copyStates, setCopyStates] = useState<Record<string, CopyState>>({});
  const [zwoImporting, setZwoImporting] = useState(false);
  const [zwoDragging, setZwoDragging] = useState(false);
  const [zwoError, setZwoError] = useState<string | null>(null);
  const [zwoImported, setZwoImported] = useState<WorkoutPreset | null>(null);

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
    activeSessionDownloadsRef.current = new Set();
    setCancelledIds((prev) => {
      const next: Record<string, boolean> = {};
      for (const id of cancelledIdsRef.current) {
        if (prev[id]) {
          next[id] = true;
        }
      }
      return next;
    });
    setLoading(true);
    setErrorMsg(null);
    setCatalogFilter("tous");
    setMassifFilter("all");
    setSearchQuery("");
    setZwoError(null);
    setZwoImported(null);
    setZwoDragging(false);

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
            extractErrorMessage(err, "Impossible de charger le catalogue.")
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

  useEffect(() => {
    if (!open) {
      return;
    }
    for (const [id, progress] of Object.entries(downloads)) {
      if (progress.status === "downloading" || progress.status === "extracting") {
        activeSessionDownloadsRef.current.add(id);
      }
    }
  }, [open, downloads]);

  const searchTokens = useMemo(() => {
    const normalized = normalizeSearchText(searchQuery);
    return normalized ? normalized.split(/\s+/).filter(Boolean) : [];
  }, [searchQuery]);

  const filterMatchedEntries = useMemo(
    () => entries.filter((entry) => matchesCatalogFilter(entry, catalogFilter)),
    [entries, catalogFilter]
  );

  const showMassifRow = useMemo(
    () => filterMatchedEntries.some(isFranceEntry),
    [filterMatchedEntries]
  );

  const massifOptions = useMemo(() => {
    return MASSIF_FILTERS.map((item) => {
      const count =
        item.id === "all"
          ? filterMatchedEntries.length
          : filterMatchedEntries.filter((entry) =>
              matchesMassifFilter(entry, item.id)
            ).length;
      return { ...item, count };
    }).filter((item) => item.id === "all" || item.count > 0);
  }, [filterMatchedEntries]);

  const filteredEntries = useMemo(
    () =>
      filterMatchedEntries.filter(
        (entry) =>
          matchesMassifFilter(entry, massifFilter) &&
          matchesCatalogSearch(entry, searchTokens)
      ),
    [filterMatchedEntries, massifFilter, searchTokens]
  );

  const handleTabKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (
      event.key === "ArrowRight" ||
      event.key === "ArrowLeft" ||
      event.key === "Home" ||
      event.key === "End"
    ) {
      event.preventDefault();
      const currentIdx = CATALOG_TABS.indexOf(activeTab);
      let nextIdx = currentIdx;
      if (event.key === "Home") {
        nextIdx = 0;
      } else if (event.key === "End") {
        nextIdx = CATALOG_TABS.length - 1;
      } else if (event.key === "ArrowRight") {
        nextIdx = (currentIdx + 1) % CATALOG_TABS.length;
      } else {
        nextIdx = (currentIdx - 1 + CATALOG_TABS.length) % CATALOG_TABS.length;
      }
      const next = CATALOG_TABS[nextIdx] ?? "catalog";
      setActiveTab(next);
      if (next === "catalog") {
        catalogTabRef.current?.focus();
      } else if (next === "add-video") {
        addVideoTabRef.current?.focus();
      } else {
        workoutsTabRef.current?.focus();
      }
    }
  };

  const handleImportZwoFile = async (file: File) => {
    setZwoError(null);
    setZwoImported(null);
    setZwoImporting(true);
    try {
      const content = await file.text();
      if (!content.trim()) {
        throw new Error("Le fichier sélectionné est vide.");
      }
      const imported = await velowayApi.importZwoWorkout(file.name, content);
      setZwoImported(imported);
      onWorkoutImported?.(imported);
    } catch (err: unknown) {
      setZwoError(
        extractErrorMessage(err, "Impossible d'importer cette séance .zwo.")
      );
    } finally {
      setZwoImporting(false);
    }
  };

  const handleZwoFileChange = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (file) {
      void handleImportZwoFile(file);
    }
  };

  const handleZwoDragOver = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    if (!zwoImporting) {
      setZwoDragging(true);
    }
  };

  const handleZwoDragLeave = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    setZwoDragging(false);
  };

  const handleZwoDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    setZwoDragging(false);
    if (zwoImporting) {
      return;
    }
    const file = event.dataTransfer.files?.[0];
    if (file) {
      void handleImportZwoFile(file);
    }
  };

  const handleCancelInstall = (entry: CatalogEntry) => {
    cancelledIdsRef.current.add(entry.id);
    activeSessionDownloadsRef.current.delete(entry.id);
    setCancelledIds((prev) => ({ ...prev, [entry.id]: true }));
    setInstallingIds((prev) => ({ ...prev, [entry.id]: false }));
    onClearDownload?.(entry.id);
    void velowayApi.cancelRouteVideo(entry.id).catch(() => undefined);
  };

  const handleInstall = async (entry: CatalogEntry) => {
    const attemptId = (installAttemptRef.current[entry.id] ?? 0) + 1;
    installAttemptRef.current[entry.id] = attemptId;
    cancelledIdsRef.current.delete(entry.id);
    setCancelledIds((prev) => {
      if (!(entry.id in prev)) {
        return prev;
      }
      const next = { ...prev };
      delete next[entry.id];
      return next;
    });
    activeSessionDownloadsRef.current.add(entry.id);
    setInstallingIds((prev) => ({ ...prev, [entry.id]: true }));
    setErrorMsg(null);
    let settledCancelled = false;
    try {
      const created = await velowayApi.installCatalogRoute(entry.id);
      if (
        installAttemptRef.current[entry.id] !== attemptId ||
        cancelledIdsRef.current.has(entry.id)
      ) {
        settledCancelled = true;
        if (installAttemptRef.current[entry.id] === attemptId) {
          onClearDownload?.(entry.id);
        }
        return;
      }
      setEntries((prev) =>
        prev.map((item) =>
          item.id === entry.id ? { ...item, installed: true } : item
        )
      );
      onRouteAdded(created);
    } catch (err: unknown) {
      if (
        installAttemptRef.current[entry.id] !== attemptId ||
        cancelledIdsRef.current.has(entry.id)
      ) {
        settledCancelled = true;
        if (installAttemptRef.current[entry.id] === attemptId) {
          activeSessionDownloadsRef.current.delete(entry.id);
          onClearDownload?.(entry.id);
        }
        return;
      }
      activeSessionDownloadsRef.current.delete(entry.id);
      const message = extractErrorMessage(
        err,
        "Échec du téléchargement du parcours."
      );
      setErrorMsg(message);
      onDownloadError?.(entry.id, message);
    } finally {
      if (installAttemptRef.current[entry.id] === attemptId) {
        if (settledCancelled) {
          cancelledIdsRef.current.delete(entry.id);
        }
        setInstallingIds((prev) => ({ ...prev, [entry.id]: false }));
      }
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
    if (normalized.includes("av1")) {
      return { label: "AV1 · Local", tone: "codec-badge--warn" };
    }
    if (normalized.includes("265") || normalized.includes("hevc")) {
      return { label: "H.265 · Local", tone: "codec-badge--neutral" };
    }
    return { label: "1080p · Local", tone: "codec-badge--optimal" };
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
              Parcours vidéo HD gratuits, téléchargés automatiquement en local.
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
            data-autofocus="true"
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
          <button
            ref={workoutsTabRef}
            id={workoutsTabId}
            type="button"
            role="tab"
            aria-selected={activeTab === "workouts"}
            tabIndex={activeTab === "workouts" ? 0 : -1}
            className="modal-tab"
            onClick={() => setActiveTab("workouts")}
          >
            Séances (.zwo)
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
                            onClick={() => {
                              setCatalogFilter(item.id);
                              setMassifFilter("all");
                            }}
                          >
                            <span>{item.label}</span>
                            <span className="filter-pill-count tabular">
                              ({count})
                            </span>
                          </button>
                        );
                      })}
                    </div>

                    {showMassifRow && (
                      <div
                        className="catalog-massif-bar"
                        role="group"
                        aria-label="Filtrer par massif ou région"
                      >
                        {massifOptions.map((item) => (
                          <button
                            key={item.id}
                            type="button"
                            className={`filter-pill filter-pill--massif ${
                              massifFilter === item.id
                                ? "filter-pill--active"
                                : ""
                            }`}
                            aria-pressed={massifFilter === item.id}
                            onClick={() => setMassifFilter(item.id)}
                          >
                            <span>{item.label}</span>
                            <span className="filter-pill-count tabular">
                              ({item.count})
                            </span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>

                  {filteredEntries.length === 0 ? (
                    <div className="empty-state">
                      <p>Aucun parcours ne correspond à cette recherche.</p>
                      <button
                        type="button"
                        className="btn btn--secondary btn--compact"
                        onClick={() => {
                          setCatalogFilter("tous");
                          setMassifFilter("all");
                          setSearchQuery("");
                        }}
                      >
                        Réinitialiser
                      </button>
                    </div>
                  ) : (
                    <ul className="catalog-list">
                      {filteredEntries.map((entry) => {
                        const rawProgress = cancelledIds[entry.id]
                          ? undefined
                          : downloads[entry.id];
                        const progress =
                          rawProgress?.status === "cancelled"
                            ? undefined
                            : rawProgress;
                        const isBusy =
                          Boolean(installingIds[entry.id]) ||
                          progress?.status === "downloading" ||
                          progress?.status === "extracting";
                        const isInstalled =
                          entry.installed ||
                          (activeSessionDownloadsRef.current.has(entry.id) &&
                            progress?.status === "ready");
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

                              {((progress && progress.status !== "ready") ||
                                isBusy) && (
                                <div className="catalog-progress">
                                  <div className="catalog-progress-row">
                                    <progress
                                      value={progress?.progressPct ?? 0}
                                      max={100}
                                      aria-label={`Progression pour ${entry.name}`}
                                    />
                                    {isBusy && (
                                      <button
                                        type="button"
                                        className="btn btn--ghost btn--compact"
                                        onClick={() =>
                                          handleCancelInstall(entry)
                                        }
                                      >
                                        Annuler
                                      </button>
                                    )}
                                  </div>
                                  <span className="catalog-progress-text tabular">
                                    {progress?.message ||
                                      (progress && progress.progressPct > 0
                                        ? `${Math.round(progress.progressPct)} %`
                                        : "Téléchargement de la vidéo locale…")}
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

          <div
            role="tabpanel"
            aria-labelledby={workoutsTabId}
            hidden={activeTab !== "workouts"}
          >
            <div className="tabpanel-inner">
              {zwoError && (
                <div role="alert" className="inline-alert">
                  {zwoError}
                </div>
              )}

              <div
                className={`zwo-dropzone ${
                  zwoDragging ? "zwo-dropzone--dragging" : ""
                }`}
                onDragOver={handleZwoDragOver}
                onDragLeave={handleZwoDragLeave}
                onDrop={handleZwoDrop}
              >
                <input
                  ref={zwoInputRef}
                  id={zwoInputId}
                  type="file"
                  accept=".zwo,.xml"
                  className="visually-hidden"
                  disabled={zwoImporting}
                  onChange={handleZwoFileChange}
                />
                <div className="zwo-dropzone-icon" aria-hidden="true">
                  <UploadIcon size={26} />
                </div>
                <h2 className="zwo-dropzone-title">
                  Importer une séance Zwift (.zwo)
                </h2>
                <p className="zwo-dropzone-desc">
                  Glissez un fichier <code>.zwo</code> ici ou sélectionnez-le
                  depuis votre ordinateur. La séance est aussitôt disponible en
                  mode <strong>Séance guidée (ERG)</strong> au démarrage de
                  n'importe quel parcours.
                </p>
                <button
                  type="button"
                  className="btn btn--primary"
                  disabled={zwoImporting}
                  onClick={() => zwoInputRef.current?.click()}
                >
                  <UploadIcon size={17} />
                  <span>
                    {zwoImporting
                      ? "Importation en cours…"
                      : "Choisir un fichier .zwo"}
                  </span>
                </button>
              </div>

              {zwoImported && (
                <div role="status" className="zwo-success-card">
                  <div className="zwo-success-header">
                    <span className="installed-pill">
                      <CheckIcon size={15} />
                      Séance importée
                    </span>
                    <span className="zwo-success-meta tabular">
                      {formatMinutesEstimate(zwoImported.totalDurationSec / 60)}{" "}
                      · {zwoImported.blocks.length}{" "}
                      {zwoImported.blocks.length > 1 ? "blocs" : "bloc"}
                    </span>
                  </div>
                  <h3 className="zwo-success-name">{zwoImported.name}</h3>
                  {zwoImported.description && (
                    <p className="zwo-success-desc">
                      {zwoImported.description}
                    </p>
                  )}
                  <p className="guide-footnote">
                    Retrouvez cette séance dans « Mode de sortie → Séance guidée
                    » avant de lancer votre prochain parcours.
                  </p>
                </div>
              )}

              <p className="guide-footnote">
                Compatible avec les séances standard Zwift, What's on Zwift,
                Intervals.icu et celles générées par Antigravity.
              </p>
            </div>
          </div>
        </div>
      </div>
    </dialog>
  );
}
