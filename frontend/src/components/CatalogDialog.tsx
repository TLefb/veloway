import {
  useEffect,
  useId,
  useRef,
  useState,
  type ChangeEvent,
  type DragEvent,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import { velowayApi } from "../api/client";
import { useModalDialog } from "../hooks/useModalDialog";
import type { CatalogEntry, DownloadProgress, RouteSummary } from "../types";
import {
  formatDifficultyLabel,
  formatDistanceKm,
  formatElevation,
} from "../utils/format";
import { CheckIcon, CloseIcon, UploadIcon } from "./Icons";

interface CatalogDialogProps {
  open: boolean;
  downloads: Record<string, DownloadProgress>;
  onClose: () => void;
  onRouteAdded: (route: RouteSummary) => void;
}

type CatalogTab = "catalog" | "gpx";

export function CatalogDialog({
  open,
  downloads,
  onClose,
  onRouteAdded,
}: CatalogDialogProps) {
  const { dialogRef, dialogProps } = useModalDialog({ open, onClose });
  const titleId = useId();
  const catalogTabId = useId();
  const gpxTabId = useId();
  const nameInputId = useId();
  const regionInputId = useId();
  const fileInputId = useId();

  const catalogTabRef = useRef<HTMLButtonElement | null>(null);
  const gpxTabRef = useRef<HTMLButtonElement | null>(null);

  const [activeTab, setActiveTab] = useState<CatalogTab>("catalog");
  const [entries, setEntries] = useState<CatalogEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [installingIds, setInstallingIds] = useState<Record<string, boolean>>({});

  const [gpxName, setGpxName] = useState("");
  const [gpxRegion, setGpxRegion] = useState("");
  const [gpxFileName, setGpxFileName] = useState<string | null>(null);
  const [gpxContent, setGpxContent] = useState<string>("");
  const [dragging, setDragging] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) {
      return;
    }
    let cancelled = false;
    setLoading(true);
    setErrorMsg(null);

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
            ? "gpx"
            : activeTab === "catalog"
              ? "gpx"
              : "catalog";
      setActiveTab(next);
      if (next === "catalog") {
        catalogTabRef.current?.focus();
      } else {
        gpxTabRef.current?.focus();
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

  const readGpxFile = async (file: File) => {
    setImportError(null);
    const text = await file.text();
    if (!text.includes("<gpx") && !text.includes("<trkpt")) {
      setImportError("Ce fichier ne semble pas contenir de trace GPX valide.");
      return;
    }
    setGpxFileName(file.name);
    setGpxContent(text);
    if (!gpxName.trim()) {
      const cleanName = file.name
        .replace(/\.gpx$/i, "")
        .replace(/[-_]+/g, " ")
        .trim();
      setGpxName(cleanName);
    }
  };

  const handleFileChange = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    if (file) {
      void readGpxFile(file);
    }
  };

  const handleDrop = (event: DragEvent<HTMLLabelElement>) => {
    event.preventDefault();
    setDragging(false);
    const file = event.dataTransfer.files?.[0];
    if (file) {
      void readGpxFile(file);
    }
  };

  const handleImportSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!gpxContent) {
      setImportError("Sélectionnez un fichier GPX avant d'importer.");
      return;
    }
    if (!gpxName.trim()) {
      setImportError("Indiquez un nom pour ce parcours.");
      return;
    }

    setImporting(true);
    setImportError(null);
    try {
      const created = await velowayApi.importGpxStreetView(
        gpxName.trim(),
        gpxRegion.trim() || "France",
        gpxContent
      );
      onRouteAdded(created);
      setGpxName("");
      setGpxRegion("");
      setGpxFileName(null);
      setGpxContent("");
      onClose();
    } catch (err: unknown) {
      setImportError(
        err instanceof Error
          ? err.message
          : "L'import du fichier GPX a échoué."
      );
    } finally {
      setImporting(false);
    }
  };

  const getCodecBadge = (codec: string) => {
    const normalized = codec.toLowerCase();
    if (normalized.includes("streaming")) {
      return { label: "Streaming HD · H.264", tone: "codec-badge--optimal" };
    }
    if (normalized.includes("264") || normalized.includes("avc")) {
      return { label: "H.264 optimal", tone: "codec-badge--optimal" };
    }
    if (normalized.includes("av1")) {
      return { label: "AV1 logiciel", tone: "codec-badge--warn" };
    }
    return { label: codec || "Vidéo", tone: "codec-badge--neutral" };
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
              Téléchargez un parcours vidéo gratuit ou importez une trace GPX en vue rue.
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
            ref={gpxTabRef}
            id={gpxTabId}
            type="button"
            role="tab"
            aria-selected={activeTab === "gpx"}
            tabIndex={activeTab === "gpx" ? 0 : -1}
            className="modal-tab"
            onClick={() => setActiveTab("gpx")}
          >
            Importer un GPX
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
                <ul className="catalog-list">
                  {entries.map((entry) => {
                    const progress = downloads[entry.id];
                    const isBusy =
                      installingIds[entry.id] ||
                      progress?.status === "downloading" ||
                      progress?.status === "extracting";
                    const isInstalled =
                      entry.installed || progress?.status === "ready";
                    const codecInfo = getCodecBadge(entry.codec);

                    return (
                      <li key={entry.id} className="catalog-row">
                        <div className="catalog-row-main">
                          <div className="catalog-row-title-line">
                            <h2 className="catalog-row-title">{entry.name}</h2>
                            <span className={`codec-badge ${codecInfo.tone}`}>
                              {codecInfo.label}
                            </span>
                          </div>
                          <p className="catalog-row-region">
                            {entry.region.toLowerCase() === entry.country.toLowerCase()
                              ? entry.country
                              : `${entry.region}, ${entry.country}`}{" "}
                            — {entry.sourceName}
                          </p>
                          <div className="catalog-row-stats">
                            <span className="tabular">
                              {formatDistanceKm(entry.distanceM)} km
                            </span>
                            <span className="tabular">
                              +{formatElevation(entry.elevationGainM)}
                            </span>
                            <span>{formatDifficultyLabel(entry.difficulty)}</span>
                            <span className="tabular">{entry.sizeLabel}</span>
                          </div>

                          {progress && progress.status !== "ready" && (
                            <div className="catalog-progress">
                              <progress
                                value={progress.progressPct}
                                max={100}
                                aria-label={`Progression pour ${entry.name}`}
                              />
                              <span className="catalog-progress-text tabular">
                                {progress.message || `${Math.round(progress.progressPct)} %`}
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
            </div>
          </div>

          <div
            role="tabpanel"
            aria-labelledby={gpxTabId}
            hidden={activeTab !== "gpx"}
          >
            <div className="tabpanel-inner">
              <form className="gpx-form" onSubmit={(e) => void handleImportSubmit(e)}>
                {importError && (
                  <div role="alert" className="inline-alert">
                    {importError}
                  </div>
                )}

                <label
                  htmlFor={fileInputId}
                  className={`gpx-dropzone ${dragging ? "gpx-dropzone--active" : ""}`}
                  onDragOver={(e) => {
                    e.preventDefault();
                    setDragging(true);
                  }}
                  onDragLeave={() => setDragging(false)}
                  onDrop={handleDrop}
                >
                  <UploadIcon size={26} />
                  <span className="gpx-dropzone-title">
                    {gpxFileName
                      ? gpxFileName
                      : "Déposez un fichier .gpx ici ou cliquez pour parcourir"}
                  </span>
                  <span className="gpx-dropzone-hint">
                    Prêt à rouler immédiatement avec Panoramax en vue rue.
                  </span>
                  <input
                    id={fileInputId}
                    type="file"
                    accept=".gpx,application/gpx+xml,text/xml"
                    className="visually-hidden"
                    onChange={handleFileChange}
                  />
                </label>

                <div className="form-grid">
                  <div className="form-field">
                    <label htmlFor={nameInputId}>Nom du parcours</label>
                    <input
                      id={nameInputId}
                      type="text"
                      value={gpxName}
                      onChange={(e) => setGpxName(e.target.value)}
                      placeholder="Col du Galibier par Valloire"
                      required
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor={regionInputId}>Région ou massif</label>
                    <input
                      id={regionInputId}
                      type="text"
                      value={gpxRegion}
                      onChange={(e) => setGpxRegion(e.target.value)}
                      placeholder="Savoie"
                    />
                  </div>
                </div>

                <div className="gpx-form-actions">
                  <button
                    type="submit"
                    className="btn btn--primary"
                    disabled={importing || !gpxContent}
                  >
                    {importing ? "Création en cours…" : "Importer un GPX"}
                  </button>
                </div>
              </form>
            </div>
          </div>
        </div>
      </div>
    </dialog>
  );
}
