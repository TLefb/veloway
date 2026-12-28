import { useEffect, useId, useState, type FormEvent } from "react";
import { useModalDialog } from "../hooks/useModalDialog";
import type { UserProfile } from "../types";
import { CloseIcon } from "./Icons";

interface SettingsDialogProps {
  open: boolean;
  profile: UserProfile;
  saving: boolean;
  onClose: () => void;
  onSave: (profile: UserProfile) => Promise<void>;
}

export function SettingsDialog({
  open,
  profile,
  saving,
  onClose,
  onSave,
}: SettingsDialogProps) {
  const { dialogRef, dialogProps } = useModalDialog({ open, onClose });
  const titleId = useId();
  const riderNameId = useId();
  const weightId = useId();
  const bikeWeightId = useId();
  const maxHrId = useId();
  const slopeId = useId();
  const googleKeyId = useId();
  const simToggleId = useId();

  const [draft, setDraft] = useState<UserProfile>(profile);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setDraft(profile);
      setErrorMsg(null);
    }
  }, [open, profile]);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    setErrorMsg(null);
    try {
      await onSave(draft);
      onClose();
    } catch (err: unknown) {
      setErrorMsg(
        err instanceof Error
          ? err.message
          : "Impossible d'enregistrer les réglages."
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
              Profil cycliste, intensité du home-trainer et source vue rue.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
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
                  value={draft.weightKg}
                  onChange={(e) =>
                    setDraft({ ...draft, weightKg: Number(e.target.value) })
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
                  value={draft.bikeWeightKg}
                  onChange={(e) =>
                    setDraft({ ...draft, bikeWeightKg: Number(e.target.value) })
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
                  value={draft.maxHr}
                  onChange={(e) =>
                    setDraft({ ...draft, maxHr: Number(e.target.value) })
                  }
                  required
                />
              </div>

              <div className="form-field">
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
            <h2 className="settings-section-title">Vue rue</h2>
            <div className="segmented-grid segmented-grid--two">
              <button
                type="button"
                className={`choice-tile ${
                  draft.streetViewProvider === "panoramax"
                    ? "choice-tile--selected"
                    : ""
                }`}
                aria-pressed={draft.streetViewProvider === "panoramax"}
                onClick={() =>
                  setDraft({ ...draft, streetViewProvider: "panoramax" })
                }
              >
                <span className="choice-tile-title">Panoramax</span>
                <span className="choice-tile-hint">Gratuit, sans clé</span>
              </button>

              <button
                type="button"
                className={`choice-tile ${
                  draft.streetViewProvider === "google"
                    ? "choice-tile--selected"
                    : ""
                }`}
                aria-pressed={draft.streetViewProvider === "google"}
                onClick={() =>
                  setDraft({ ...draft, streetViewProvider: "google" })
                }
              >
                <span className="choice-tile-title">Google Street View</span>
                <span className="choice-tile-hint">Clé API personnelle</span>
              </button>
            </div>

            {draft.streetViewProvider === "google" && (
              <div className="form-field settings-apikey-field">
                <label htmlFor={googleKeyId}>Clé API Google Street View</label>
                <input
                  id={googleKeyId}
                  type="password"
                  autoComplete="off"
                  value={draft.googleStreetViewApiKey}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      googleStreetViewApiKey: e.target.value,
                    })
                  }
                  placeholder="AIza…"
                />
              </div>
            )}
          </section>

          <section className="settings-section">
            <h2 className="settings-section-title">Capteurs et tests</h2>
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
        </div>

        <div className="modal-footer">
          <button type="button" className="btn btn--secondary" onClick={onClose}>
            Annuler
          </button>
          <button type="submit" className="btn btn--primary" disabled={saving}>
            {saving ? "Enregistrement…" : "Enregistrer les réglages"}
          </button>
        </div>
      </form>
    </dialog>
  );
}
