import { useEffect, useId, useRef, useState } from "react";
import { velowayApi } from "../api/client";
import { useModalDialog } from "../hooks/useModalDialog";
import type { DebugLogSnapshot, SensorState, UserProfile } from "../types";
import { extractErrorMessage } from "../utils/errors";
import { getHrZoneColor, isValidRemoteDebugUrl } from "../utils/format";
import {
  BikeIcon,
  BluetoothIcon,
  CheckIcon,
  CloseIcon,
  CopyIcon,
  HeartIcon,
} from "./Icons";

interface SensorDialogProps {
  open: boolean;
  sensors: SensorState;
  profile: UserProfile;
  onClose: () => void;
  onScan: () => Promise<void>;
  onTestResistance: () => Promise<SensorState>;
  onToggleSimulator: (enabled: boolean) => Promise<void>;
  onSensorsChange: (next: SensorState) => void;
}

const HR_ZONE_SHORT = [
  "Z1 Récup",
  "Z2 Endurance",
  "Z3 Tempo",
  "Z4 Seuil",
  "Z5 Max",
] as const;

function estimateHrZone(
  hrBpm: number | null,
  maxHr: number,
  restingHr: number
): number | null {
  if (hrBpm === null || hrBpm <= 0 || maxHr <= 0) {
    return null;
  }
  const ratio =
    maxHr > restingHr
      ? (hrBpm - restingHr) / (maxHr - restingHr)
      : hrBpm / maxHr;
  if (ratio < 0.6) {
    return 1;
  }
  if (ratio < 0.7) {
    return 2;
  }
  if (ratio < 0.8) {
    return 3;
  }
  if (ratio < 0.9) {
    return 4;
  }
  return 5;
}

function getDeviceBadge(
  connected: boolean,
  scanning: boolean,
  simulatorActive: boolean
): { label: string; tone: "connected" | "scanning" | "sim" | "idle" } {
  if (simulatorActive) {
    return { label: "Simulateur actif", tone: "sim" };
  }
  if (connected) {
    return { label: "Connecté", tone: "connected" };
  }
  if (scanning) {
    return { label: "Recherche…", tone: "scanning" };
  }
  return { label: "Non connecté", tone: "idle" };
}

export function SensorDialog({
  open,
  sensors,
  profile,
  onClose,
  onScan,
  onTestResistance,
  onToggleSimulator,
  onSensorsChange,
}: SensorDialogProps) {
  const { dialogRef, dialogProps } = useModalDialog({ open, onClose });
  const titleId = useId();
  const simToggleId = useId();

  const [testingResistance, setTestingResistance] = useState(false);
  const [testConfirmed, setTestConfirmed] = useState(false);
  const [scanningPending, setScanningPending] = useState(false);
  const [togglingSimulator, setTogglingSimulator] = useState(false);
  const [confirmSimSwitch, setConfirmSimSwitch] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [debugSnapshot, setDebugSnapshot] = useState<DebugLogSnapshot | null>(
    null
  );
  const [debugExpanded, setDebugExpanded] = useState(false);
  const [debugLoading, setDebugLoading] = useState(false);
  const [debugCopied, setDebugCopied] = useState(false);
  const feedbackTimerRef = useRef<number | null>(null);
  const debugCopyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    if (!open) {
      setErrorMsg(null);
      setTestConfirmed(false);
      setConfirmSimSwitch(false);
      setDebugExpanded(false);
      setDebugCopied(false);
      setDebugLoading(false);
      if (feedbackTimerRef.current !== null) {
        window.clearTimeout(feedbackTimerRef.current);
        feedbackTimerRef.current = null;
      }
      if (debugCopyTimerRef.current !== null) {
        window.clearTimeout(debugCopyTimerRef.current);
        debugCopyTimerRef.current = null;
      }
      return;
    }

    let active = true;
    const pollSensors = async () => {
      try {
        const fresh = await velowayApi.getSensorState();
        if (active) {
          onSensorsChange(fresh);
        }
      } catch {
        return;
      }
    };

    void pollSensors();
    const intervalId = window.setInterval(() => {
      void pollSensors();
    }, 1000);

    return () => {
      active = false;
      window.clearInterval(intervalId);
    };
  }, [open, onSensorsChange]);

  useEffect(() => {
    return () => {
      if (feedbackTimerRef.current !== null) {
        window.clearTimeout(feedbackTimerRef.current);
      }
      if (debugCopyTimerRef.current !== null) {
        window.clearTimeout(debugCopyTimerRef.current);
      }
    };
  }, []);

  const trainerBadge = getDeviceBadge(
    sensors.trainerConnected,
    sensors.scanning,
    sensors.simulatorActive
  );
  const hrBadge = getDeviceBadge(
    sensors.hrConnected,
    sensors.scanning,
    sensors.simulatorActive
  );

  const livePowerW = Math.round(sensors.livePowerW ?? 0);
  const liveCadenceRpm = Math.round(sensors.liveCadenceRpm ?? 0);
  const liveHrBpm =
    sensors.liveHrBpm !== null && sensors.liveHrBpm !== undefined
      ? Math.round(sensors.liveHrBpm)
      : null;
  const estimatedZone = estimateHrZone(
    liveHrBpm,
    profile.maxHr,
    profile.restingHr
  );
  const zoneColor = getHrZoneColor(estimatedZone);
  const zoneLabel =
    estimatedZone !== null ? HR_ZONE_SHORT[estimatedZone - 1] ?? null : null;

  const canTestResistance =
    (sensors.trainerConnected || sensors.simulatorActive) && !testingResistance;

  const handleTestResistance = async () => {
    setTestingResistance(true);
    setErrorMsg(null);
    if (feedbackTimerRef.current !== null) {
      window.clearTimeout(feedbackTimerRef.current);
      feedbackTimerRef.current = null;
    }
    try {
      await onTestResistance();
      setTestConfirmed(true);
      feedbackTimerRef.current = window.setTimeout(() => {
        setTestConfirmed(false);
        feedbackTimerRef.current = null;
      }, 3000);
    } catch (err: unknown) {
      setErrorMsg(
        extractErrorMessage(
          err,
          "Impossible d'envoyer le test de résistance au home-trainer."
        )
      );
    } finally {
      setTestingResistance(false);
    }
  };

  const handleScan = async () => {
    setScanningPending(true);
    setErrorMsg(null);
    try {
      await onScan();
    } catch (err: unknown) {
      setErrorMsg(
        extractErrorMessage(
          err,
          "Impossible de relancer la recherche Bluetooth."
        )
      );
    } finally {
      setScanningPending(false);
    }
  };

  const handleToggleSimulator = async (enabled: boolean) => {
    setTogglingSimulator(true);
    setErrorMsg(null);
    try {
      await onToggleSimulator(enabled);
    } catch (err: unknown) {
      setErrorMsg(
        extractErrorMessage(err, "Impossible de modifier le mode simulateur.")
      );
    } finally {
      setTogglingSimulator(false);
    }
  };

  const handleCopyDebugLog = async () => {
    setDebugLoading(true);
    setErrorMsg(null);
    if (debugCopyTimerRef.current !== null) {
      window.clearTimeout(debugCopyTimerRef.current);
      debugCopyTimerRef.current = null;
    }
    try {
      const snapshot = await velowayApi.getDebugLog();
      setDebugSnapshot(snapshot);
      try {
        if (!navigator.clipboard || typeof navigator.clipboard.writeText !== "function") {
          throw new Error("Clipboard unavailable");
        }
        await navigator.clipboard.writeText(snapshot.log);
        setDebugCopied(true);
        debugCopyTimerRef.current = window.setTimeout(() => {
          setDebugCopied(false);
          debugCopyTimerRef.current = null;
        }, 2500);
      } catch {
        setDebugCopied(false);
        setDebugExpanded(true);
      }
    } catch (err: unknown) {
      setErrorMsg(
        extractErrorMessage(err, "Impossible de lire le journal de diagnostic.")
      );
    } finally {
      setDebugLoading(false);
    }
  };

  const handleToggleDebugLog = async () => {
    if (debugExpanded) {
      setDebugExpanded(false);
      return;
    }
    setDebugExpanded(true);
    setDebugLoading(true);
    setErrorMsg(null);
    try {
      const snapshot = await velowayApi.getDebugLog();
      setDebugSnapshot(snapshot);
    } catch (err: unknown) {
      setErrorMsg(
        extractErrorMessage(err, "Impossible de lire le journal de diagnostic.")
      );
    } finally {
      setDebugLoading(false);
    }
  };

  const displayedDebugLines = (() => {
    const raw = debugSnapshot?.log.trim();
    if (!raw) {
      return "Aucune entrée de diagnostic enregistrée pour le moment.";
    }
    const lines = raw.split(/\r?\n/);
    return lines.slice(-200).join("\n");
  })();

  const displayedError =
    errorMsg ?? (!sensors.simulatorActive ? sensors.lastError : null);

  return (
    <dialog
      ref={dialogRef}
      className="modal-dialog modal-dialog--sensors"
      aria-labelledby={titleId}
      {...dialogProps}
    >
      <div className="modal-shell">
        <div className="modal-header">
          <div>
            <h1 id={titleId} className="modal-title">
              Capteurs Bluetooth
            </h1>
            <p className="modal-subtitle">
              Diagnostic en direct du home-trainer et de la ceinture cardiaque.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Fermer la fenêtre des capteurs Bluetooth"
          >
            <CloseIcon size={20} />
          </button>
        </div>

        <div className="modal-body modal-body--scroll">
          {displayedError && (
            <div role="alert" className="inline-alert">
              {displayedError}
            </div>
          )}

          <div className="sensor-cards-grid">
            <section
              className="sensor-card"
              aria-label="Home-trainer FTMS Tacx Flux 2"
            >
              <div className="sensor-card-header">
                <div className="sensor-card-identity">
                  <span className="sensor-card-icon" aria-hidden="true">
                    <BikeIcon size={20} />
                  </span>
                  <div>
                    <h2 className="sensor-card-title">Home-trainer</h2>
                    <p className="sensor-card-protocol">FTMS · Tacx Flux 2</p>
                  </div>
                </div>
                <span
                  className={`sensor-status-badge sensor-status-badge--${trainerBadge.tone}`}
                >
                  <span className="sensor-dot" aria-hidden="true" />
                  <span>{trainerBadge.label}</span>
                </span>
              </div>

              <p className="sensor-device-name">
                {sensors.simulatorActive
                  ? "Simulateur actif"
                  : sensors.trainerName ?? "Aucun home-trainer détecté"}
              </p>

              <div className="sensor-live-strip">
                <div className="sensor-live-metric">
                  <span className="sensor-live-label">Puissance</span>
                  <span className="sensor-live-value tabular">
                    {livePowerW}
                    <span className="sensor-live-unit"> W</span>
                  </span>
                </div>
                <div className="sensor-live-metric">
                  <span className="sensor-live-label">Cadence</span>
                  <span className="sensor-live-value tabular">
                    {liveCadenceRpm}
                    <span className="sensor-live-unit"> rpm</span>
                  </span>
                </div>
              </div>

              <div className="sensor-command-row">
                <span className="sensor-command-label">
                  Dernière commande FTMS
                </span>
                <span className="sensor-command-value tabular">
                  {sensors.lastTrainerCommand ?? "En attente"}
                </span>
              </div>

              <div className="sensor-card-footer">
                <button
                  type="button"
                  className="btn btn--secondary sensor-test-btn"
                  disabled={!canTestResistance}
                  onClick={() => void handleTestResistance()}
                >
                  <span>Tester la résistance (+6 % · 3 s)</span>
                </button>
                {testConfirmed && (
                  <p role="status" className="sensor-test-feedback">
                    <CheckIcon size={15} />
                    <span>Test +6 % envoyé au home-trainer…</span>
                  </p>
                )}
              </div>
            </section>

            <section
              className="sensor-card"
              aria-label="Ceinture cardiaque HRS Polar H10"
            >
              <div className="sensor-card-header">
                <div className="sensor-card-identity">
                  <span className="sensor-card-icon" aria-hidden="true">
                    <HeartIcon size={20} />
                  </span>
                  <div>
                    <h2 className="sensor-card-title">Ceinture cardiaque</h2>
                    <p className="sensor-card-protocol">HRS · Polar H10</p>
                  </div>
                </div>
                <span
                  className={`sensor-status-badge sensor-status-badge--${hrBadge.tone}`}
                >
                  <span className="sensor-dot" aria-hidden="true" />
                  <span>{hrBadge.label}</span>
                </span>
              </div>

              <p className="sensor-device-name">
                {sensors.simulatorActive
                  ? "FC simulée"
                  : sensors.hrName ?? "Aucune ceinture détectée"}
              </p>

              <div className="sensor-hr-readout">
                <div className="sensor-hr-main">
                  <span className="sensor-hr-bpm tabular">
                    {liveHrBpm !== null ? liveHrBpm : "--"}
                  </span>
                  <span className="sensor-live-unit">bpm</span>
                </div>
                {zoneLabel && (
                  <span
                    className="sensor-hr-zone-badge tabular"
                    style={{
                      borderColor: zoneColor,
                      color: zoneColor,
                    }}
                  >
                    {zoneLabel}
                  </span>
                )}
              </div>

              <p className="sensor-hr-meta tabular">
                Zones calculées sur FC max {profile.maxHr} bpm
              </p>
            </section>
          </div>

          {!sensors.simulatorActive &&
            (sensors.discoveredDevices?.length ?? 0) > 0 && (
              <section
                className="sensor-discovered-section"
                aria-label="Périphériques Bluetooth détectés"
              >
                <h2 className="sensor-discovered-title">
                  Périphériques Bluetooth détectés
                </h2>
                <ul className="sensor-discovered-list">
                  {sensors.discoveredDevices?.map((device, idx) => (
                    <li
                      key={`${device}-${idx}`}
                      className="sensor-discovered-chip"
                    >
                      {device}
                    </li>
                  ))}
                </ul>
              </section>
            )}

          {!sensors.simulatorActive &&
            (!sensors.trainerConnected || !sensors.hrConnected) && (
              <p className="sensor-ble-tip">
                Astuce : fermez Incyclist, Zwift ou Tacx Desktop s&apos;ils sont ouverts en arrière-plan (un capteur Bluetooth ne peut se connecter qu&apos;à une seule application à la fois), puis pédalez 2 tours.
              </p>
            )}

          <div className="toggle-row">
            <div>
              <label htmlFor={simToggleId} className="toggle-row-title">
                Mode Simulateur
              </label>
              <p className="toggle-row-hint">
                Simule la puissance, la cadence et la fréquence cardiaque sans capteurs Bluetooth.
              </p>
            </div>
            <input
              id={simToggleId}
              type="checkbox"
              className="switch-input"
              checked={sensors.simulatorActive}
              disabled={togglingSimulator}
              onChange={(e) => {
                const nextEnabled = e.target.checked;
                if (
                  nextEnabled &&
                  !sensors.simulatorActive &&
                  (sensors.trainerConnected || sensors.hrConnected)
                ) {
                  setConfirmSimSwitch(true);
                  return;
                }
                setConfirmSimSwitch(false);
                void handleToggleSimulator(nextEnabled);
              }}
            />
          </div>

          {confirmSimSwitch &&
            !sensors.simulatorActive &&
            (sensors.trainerConnected || sensors.hrConnected) && (
              <div role="alert" className="inline-warning sensor-sim-confirm">
                <span>
                  Un capteur Bluetooth est actuellement connecté. Activer le mode
                  simulateur le déconnectera.
                </span>
                <div className="sensor-sim-confirm-actions">
                  <button
                    type="button"
                    className="btn btn--primary btn--compact"
                    disabled={togglingSimulator}
                    onClick={() => {
                      setConfirmSimSwitch(false);
                      void handleToggleSimulator(true);
                    }}
                  >
                    Confirmer le simulateur
                  </button>
                  <button
                    type="button"
                    className="btn btn--ghost btn--compact"
                    disabled={togglingSimulator}
                    onClick={() => setConfirmSimSwitch(false)}
                  >
                    Annuler
                  </button>
                </div>
              </div>
            )}

          <p className="sensor-tip-box">
            Pédalez 2 tours de pédalier pour réveiller votre Tacx Flux 2 et humidifiez les électrodes du Polar H10 avant de lancer la recherche.
          </p>

          <section
            className="sensor-debug-row"
            aria-label="Journal de diagnostic (BLE & physique)"
          >
            <div className="sensor-debug-header">
              <div className="sensor-debug-heading">
                <span className="sensor-debug-title">
                  Journal de diagnostic (BLE &amp; physique)
                </span>
                {Boolean(profile.remoteDebugEnabled) &&
                  isValidRemoteDebugUrl(profile.remoteDebugUrl) && (
                    <span className="sensor-homy-pill" role="status">
                      <span className="sensor-dot" aria-hidden="true" />
                      <span>Flux Homy actif</span>
                    </span>
                  )}
              </div>
              <div className="sensor-debug-actions">
                <button
                  type="button"
                  className="btn btn--secondary btn--compact"
                  disabled={debugLoading}
                  onClick={() => void handleCopyDebugLog()}
                >
                  {!debugCopied && <CopyIcon size={14} />}
                  <span>
                    {debugCopied ? "Log copié ✓" : "Copier le log de diagnostic"}
                  </span>
                </button>
                <button
                  type="button"
                  className="btn btn--ghost btn--compact"
                  aria-expanded={debugExpanded}
                  disabled={debugLoading && !debugExpanded}
                  onClick={() => void handleToggleDebugLog()}
                >
                  {debugExpanded ? "Masquer le log" : "Afficher le log"}
                </button>
              </div>
            </div>
            {debugExpanded && (
              <>
                <p className="sensor-debug-path">
                  Fichier :{" "}
                  {debugSnapshot?.filePath ??
                    "%LOCALAPPDATA%\\Veloway\\debug-telemetry.log"}
                </p>
                <pre className="sensor-debug-pre">
                  {debugLoading && !debugSnapshot
                    ? "Chargement du journal…"
                    : displayedDebugLines}
                </pre>
              </>
            )}
          </section>
        </div>

        <div className="modal-footer modal-footer--split">
          <button
            type="button"
            className="btn btn--primary"
            disabled={
              sensors.scanning || sensors.simulatorActive || scanningPending
            }
            onClick={() => void handleScan()}
          >
            <BluetoothIcon size={16} />
            <span>
              {sensors.scanning || scanningPending
                ? "Recherche Bluetooth…"
                : "Relancer la recherche Bluetooth"}
            </span>
          </button>

          <button
            type="button"
            className="btn btn--secondary"
            onClick={onClose}
          >
            Fermer
          </button>
        </div>
      </div>
    </dialog>
  );
}
