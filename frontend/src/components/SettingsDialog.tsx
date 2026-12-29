import { useEffect, useId, useState, type FormEvent } from "react";
import { useModalDialog } from "../hooks/useModalDialog";
import type {
  UpdateCheckResult,
  UpdateProgress,
  UserProfile,
} from "../types";
import { extractErrorMessage } from "../utils/errors";
import { isValidRemoteDebugUrl } from "../utils/format";
import { CloseIcon, DownloadIcon } from "./Icons";

const DEFAULT_REMOTE_DEBUG_URL = "https://veloway.homylab.dev/v1/telemetry";

interface SettingsDialogProps {
  open: boolean;
  profile: UserProfile;
  saving: boolean;
  appVersion: string;
  updaterSupported: boolean;
  availableUpdate: UpdateCheckResult | null;
  checkingUpdate: boolean;
  updateStatusMsg: string | null;
  installingUpdate: boolean;
  updateProgress: UpdateProgress | null;
  onCheckForUpdate: () => void;
  onInstallUpdate: () => void;
  onClose: () => void;
  onSave: (profile: UserProfile) => Promise<void>;
}

interface NumericFieldsDraft {
  weightKg: string;
  bikeWeightKg: string;
  maxHr: string;
  ftpWatts: string;
  weeklyGoalKm: string;
}

function buildNumericDraft(source: UserProfile): NumericFieldsDraft {
  return {
    weightKg: String(source.weightKg),
    bikeWeightKg: String(source.bikeWeightKg),
    maxHr: String(source.maxHr),
    ftpWatts: String(source.ftpWatts ?? 200),
    weeklyGoalKm: String(source.weeklyGoalKm ?? 80),
  };
}

function parseNumberField(
  raw: string,
  min: number,
  max: number
): number | null {
  const normalized = raw.trim().replace(",", ".");
  if (!normalized) {
    return null;
  }
  const value = Number(normalized);
  if (!Number.isFinite(value) || value < min || value > max) {
    return null;
  }
  return value;
}

export function SettingsDialog({
  open,
  profile,
  saving,
  appVersion,
  updaterSupported,
  availableUpdate,
  checkingUpdate,
  updateStatusMsg,
  installingUpdate,
  updateProgress,
  onCheckForUpdate,
  onInstallUpdate,
  onClose,
  onSave,
}: SettingsDialogProps) {
  const { dialogRef, dialogProps } = useModalDialog({
    open,
    onClose,
    preventClose: installingUpdate,
  });
  const titleId = useId();
  const riderNameId = useId();
  const weightId = useId();
  const bikeWeightId = useId();
  const maxHrId = useId();
  const ftpId = useId();
  const weeklyGoalId = useId();
  const slopeId = useId();
  const autoPauseId = useId();
  const simToggleId = useId();
  const remoteDebugToggleId = useId();
  const remoteDebugHintId = useId();
  const remoteDebugUrlId = useId();
  const remoteDebugTokenId = useId();

  const normalizeDraft = (source: UserProfile): UserProfile => ({
    ...source,
    ftpWatts: source.ftpWatts ?? 200,
    autoPause: source.autoPause ?? true,
    weeklyGoalKm: source.weeklyGoalKm ?? 80,
    remoteDebugEnabled: Boolean(source.remoteDebugEnabled),
    remoteDebugUrl:
      source.remoteDebugUrl && source.remoteDebugUrl.trim().length > 0
        ? source.remoteDebugUrl
        : DEFAULT_REMOTE_DEBUG_URL,
    remoteDebugToken: source.remoteDebugToken ?? "",
  });

  const [draft, setDraft] = useState<UserProfile>(() => normalizeDraft(profile));
  const [numDraft, setNumDraft] = useState<NumericFieldsDraft>(() =>
    buildNumericDraft(profile)
  );
  const [showRemoteToken, setShowRemoteToken] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setDraft(normalizeDraft(profile));
      setNumDraft(buildNumericDraft(profile));
      setShowRemoteToken(false);
      setErrorMsg(null);
    }
  }, [open, profile]);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (installingUpdate) {
      return;
    }
    setErrorMsg(null);

    const trimmedName = draft.riderName.trim();
    if (!trimmedName) {
      setErrorMsg("Veuillez renseigner votre prénom.");
      return;
    }

    const weightKg = parseNumberField(numDraft.weightKg, 35, 180);
    if (weightKg === null) {
      setErrorMsg("Le poids du cycliste doit être compris entre 35 et 180 kg.");
      return;
    }
    const bikeWeightKg = parseNumberField(numDraft.bikeWeightKg, 4, 25);
    if (bikeWeightKg === null) {
      setErrorMsg("Le poids du vélo doit être compris entre 4 et 25 kg.");
      return;
    }
    const maxHr = parseNumberField(numDraft.maxHr, 120, 220);
    if (maxHr === null) {
      setErrorMsg(
        "La fréquence cardiaque maximale doit être comprise entre 120 et 220 bpm."
      );
      return;
    }
    const ftpWatts = parseNumberField(numDraft.ftpWatts, 80, 500);
    if (ftpWatts === null) {
      setErrorMsg("La FTP doit être comprise entre 80 et 500 W.");
      return;
    }
    const weeklyGoalKm = parseNumberField(numDraft.weeklyGoalKm, 10, 500);
    if (weeklyGoalKm === null) {
      setErrorMsg(
        "L'objectif hebdomadaire doit être compris entre 10 et 500 km."
      );
      return;
    }

    const remoteEnabled = Boolean(draft.remoteDebugEnabled);
    const trimmedRemoteUrl = (draft.remoteDebugUrl ?? "").trim();
    if (remoteEnabled && !isValidRemoteDebugUrl(trimmedRemoteUrl)) {
      setErrorMsg(
        "L'URL du collecteur Homy doit utiliser HTTPS (ou HTTP local : 127.0.0.1, localhost, [::1])."
      );
      return;
    }

    try {
      await onSave({
        ...draft,
        riderName: trimmedName,
        weightKg,
        bikeWeightKg,
        maxHr: Math.round(maxHr),
        ftpWatts: Math.round(ftpWatts),
        weeklyGoalKm: Math.round(weeklyGoalKm),
        remoteDebugEnabled: remoteEnabled,
        remoteDebugUrl: remoteEnabled
          ? trimmedRemoteUrl
          : trimmedRemoteUrl || DEFAULT_REMOTE_DEBUG_URL,
        remoteDebugToken: (draft.remoteDebugToken ?? "").trim(),
        streetViewProvider: profile.streetViewProvider,
        googleStreetViewApiKey: profile.googleStreetViewApiKey,
      });
      onClose();
    } catch (err: unknown) {
      setErrorMsg(
        extractErrorMessage(err, "Impossible d'enregistrer les réglages.")
      );
    }
  };

  return (
    <dialog
      ref={dialogRef}
      className="modal-dialog modal-dialog--settings"
      aria-labelledby={titleId}
      {...dialogProps}
    >
      <form className="modal-shell" onSubmit={(e) => void handleSubmit(e)}>
        <div className="modal-header">
          <div>
            <h1 id={titleId} className="modal-title">
              Réglages
            </h1>
            <p className="modal-subtitle">
              Profil cycliste et intensité du home-trainer.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            disabled={installingUpdate}
            onClick={onClose}
            aria-label="Fermer les réglages"
          >
            <CloseIcon size={20} />
          </button>
        </div>

        <div className="modal-body modal-body--scroll">
          {errorMsg && (
            <div role="alert" className="inline-alert">
              {errorMsg}
            </div>
          )}

          <section className="settings-section">
            <h2 className="settings-section-title">Profil cycliste</h2>
            <div className="form-grid">
              <div className="form-field form-field--full">
                <label htmlFor={riderNameId}>Prénom</label>
                <input
                  id={riderNameId}
                  type="text"
                  autoComplete="given-name"
                  value={draft.riderName}
                  onChange={(e) =>
                    setDraft({ ...draft, riderName: e.target.value })
                  }
                  required
                  data-autofocus="true"
                  autoFocus
                />
              </div>

              <div className="form-field">
                <label htmlFor={weightId}>Poids du cycliste (kg)</label>
                <input
                  id={weightId}
                  type="number"
                  min={35}
                  max={180}
                  step={0.5}
                  value={numDraft.weightKg}
                  onChange={(e) =>
                    setNumDraft({ ...numDraft, weightKg: e.target.value })
                  }
                  required
                />
              </div>

              <div className="form-field">
                <label htmlFor={bikeWeightId}>Poids du vélo (kg)</label>
                <input
                  id={bikeWeightId}
                  type="number"
                  min={4}
                  max={25}
                  step={0.5}
                  value={numDraft.bikeWeightKg}
                  onChange={(e) =>
                    setNumDraft({ ...numDraft, bikeWeightKg: e.target.value })
                  }
                  required
                />
              </div>

              <div className="form-field">
                <label htmlFor={maxHrId}>Fréquence cardiaque max (bpm)</label>
                <input
                  id={maxHrId}
                  type="number"
                  min={120}
                  max={220}
                  step={1}
                  value={numDraft.maxHr}
                  onChange={(e) =>
                    setNumDraft({ ...numDraft, maxHr: e.target.value })
                  }
                  required
                />
              </div>

              <div className="form-field">
                <label htmlFor={ftpId}>FTP (W)</label>
                <input
                  id={ftpId}
                  type="number"
                  min={80}
                  max={500}
                  step={5}
                  value={numDraft.ftpWatts}
                  onChange={(e) =>
                    setNumDraft({ ...numDraft, ftpWatts: e.target.value })
                  }
                  required
                />
                <span className="form-field-hint">
                  Puissance seuil pour calibrer les séances ERG.
                </span>
              </div>

              <div className="form-field form-field--full">
                <label htmlFor={weeklyGoalId}>Objectif hebdomadaire (km)</label>
                <input
                  id={weeklyGoalId}
                  type="number"
                  min={10}
                  max={500}
                  step={5}
                  value={numDraft.weeklyGoalKm}
                  onChange={(e) =>
                    setNumDraft({
                      ...numDraft,
                      weeklyGoalKm: e.target.value,
                    })
                  }
                  required
                />
                <span className="form-field-hint">
                  Distance visée chaque semaine dans votre tableau de bord personnel.
                </span>
              </div>

              <div className="form-field form-field--full">
                <div className="slider-field-header">
                  <label htmlFor={slopeId}>Intensité des côtes</label>
                  <span className="slider-field-value tabular">
                    {draft.slopeIntensityPct} %
                  </span>
                </div>
                <input
                  id={slopeId}
                  type="range"
                  min={25}
                  max={100}
                  step={5}
                  value={draft.slopeIntensityPct}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      slopeIntensityPct: Number(e.target.value),
                    })
                  }
                />
              </div>
            </div>
          </section>

          <section className="settings-section">
            <h2 className="settings-section-title">Capteurs et tests</h2>
            <div className="toggle-row">
              <div>
                <label htmlFor={autoPauseId} className="toggle-row-title">
                  Pause automatique
                </label>
                <p className="toggle-row-hint">
                  Met la sortie en pause automatiquement dès que vous arrêtez de pédaler 3 secondes. Les pauses en cours de route sont comptées dans le résumé, la pause finale avant l'arrêt est ignorée.
                </p>
              </div>
              <input
                id={autoPauseId}
                type="checkbox"
                className="switch-input"
                checked={draft.autoPause}
                onChange={(e) =>
                  setDraft({ ...draft, autoPause: e.target.checked })
                }
              />
            </div>

            <div className="toggle-row">
              <div>
                <label htmlFor={simToggleId} className="toggle-row-title">
                  Mode simulateur
                </label>
                <p className="toggle-row-hint">
                  Simule la puissance, la cadence et la fréquence cardiaque sans home-trainer connecté.
                </p>
              </div>
              <input
                id={simToggleId}
                type="checkbox"
                className="switch-input"
                checked={draft.useSimulator}
                onChange={(e) =>
                  setDraft({ ...draft, useSimulator: e.target.checked })
                }
              />
            </div>
          </section>

          <section className="settings-section">
            <h2 className="settings-section-title">
              Application et mises à jour
            </h2>
            <div className="settings-version-row">
              <div className="settings-version-meta">
                <div className="settings-version-heading">
                  <span className="toggle-row-title tabular">
                    Veloway v{appVersion}
                  </span>
                  {availableUpdate?.available &&
                    availableUpdate.latestVersion && (
                      <span className="settings-version-tag tabular">
                        v{availableUpdate.latestVersion} disponible
                      </span>
                    )}
                </div>
                {!availableUpdate?.available && !updaterSupported && (
                  <p className="toggle-row-hint">
                    Les mises à jour automatiques sont actives dans l'application Windows.
                  </p>
                )}
                {updateStatusMsg && (
                  <p className="settings-version-status" role="status">
                    {updateStatusMsg}
                  </p>
                )}
                {installingUpdate && (
                  <div className="update-banner-progress">
                    <progress
                      value={
                        updateProgress && updateProgress.totalBytes !== null
                          ? Math.max(
                              0,
                              Math.min(100, updateProgress.progressPct)
                            )
                          : undefined
                      }
                      max={100}
                      aria-label="Installation de la mise à jour"
                    />
                    <span className="update-banner-progress-text tabular">
                      {updateProgress
                        ? updateProgress.totalBytes !== null
                          ? `${updateProgress.message} (${Math.round(updateProgress.progressPct)} %)`
                          : updateProgress.message
                        : "Téléchargement de la mise à jour…"}
                    </span>
                  </div>
                )}
              </div>
              <div className="settings-version-actions">
                {availableUpdate?.available ? (
                  <button
                    type="button"
                    className="btn btn--primary btn--compact"
                    disabled={installingUpdate}
                    onClick={onInstallUpdate}
                  >
                    <DownloadIcon size={16} />
                    <span>
                      {installingUpdate
                        ? "Installation…"
                        : "Installer et redémarrer"}
                    </span>
                  </button>
                ) : updaterSupported ? (
                  <button
                    type="button"
                    className="btn btn--secondary btn--compact"
                    disabled={checkingUpdate}
                    onClick={onCheckForUpdate}
                  >
                    {checkingUpdate
                      ? "Recherche…"
                      : "Rechercher une mise à jour"}
                  </button>
                ) : null}
              </div>
            </div>

            <div className="toggle-row">
              <div>
                <label
                  htmlFor={remoteDebugToggleId}
                  className="toggle-row-title"
                >
                  Envoyer le flux de debug vers Homy
                </label>
                <p id={remoteDebugHintId} className="toggle-row-hint">
                  Transmet les trames Bluetooth brutes et la télémétrie toutes les 3 s vers votre serveur Homy pour diagnostiquer le home-trainer.
                </p>
              </div>
              <input
                id={remoteDebugToggleId}
                type="checkbox"
                className="switch-input"
                aria-describedby={remoteDebugHintId}
                checked={Boolean(draft.remoteDebugEnabled)}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    remoteDebugEnabled: e.target.checked,
                  })
                }
              />
            </div>

            {draft.remoteDebugEnabled && (
              <div className="settings-debug-fields">
                <div className="form-field">
                  <label htmlFor={remoteDebugUrlId}>
                    URL du collecteur Homy
                  </label>
                  <input
                    id={remoteDebugUrlId}
                    type="url"
                    autoComplete="off"
                    autoCorrect="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    placeholder={DEFAULT_REMOTE_DEBUG_URL}
                    value={draft.remoteDebugUrl ?? DEFAULT_REMOTE_DEBUG_URL}
                    onChange={(e) =>
                      setDraft({ ...draft, remoteDebugUrl: e.target.value })
                    }
                    required
                  />
                </div>

                <div className="form-field">
                  <label htmlFor={remoteDebugTokenId}>
                    Clé d&apos;accès (token Bearer)
                  </label>
                  <div className="token-input-row">
                    <input
                      id={remoteDebugTokenId}
                      type={showRemoteToken ? "text" : "password"}
                      autoComplete="off"
                      autoCorrect="off"
                      autoCapitalize="none"
                      spellCheck={false}
                      value={draft.remoteDebugToken ?? ""}
                      onChange={(e) =>
                        setDraft({ ...draft, remoteDebugToken: e.target.value })
                      }
                    />
                    <button
                      type="button"
                      className="btn btn--secondary btn--compact"
                      aria-pressed={showRemoteToken}
                      onClick={() => setShowRemoteToken((prev) => !prev)}
                    >
                      {showRemoteToken ? "Masquer" : "Afficher"}
                    </button>
                  </div>
                </div>
              </div>
            )}
          </section>
        </div>

        <div className="modal-footer">
          <button
            type="button"
            className="btn btn--secondary"
            disabled={installingUpdate}
            onClick={onClose}
          >
            Annuler
          </button>
          <button
            type="submit"
            className="btn btn--primary"
            disabled={saving || installingUpdate}
          >
            {saving ? "Enregistrement…" : "Enregistrer les réglages"}
          </button>
        </div>
      </form>
    </dialog>
  );
}
