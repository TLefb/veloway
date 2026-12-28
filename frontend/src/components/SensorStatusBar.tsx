import type { SensorState } from "../types";
import { BikeIcon, BluetoothIcon, HeartIcon } from "./Icons";

interface SensorStatusBarProps {
  sensors: SensorState;
  onScan: () => void;
}

export function SensorStatusBar({ sensors, onScan }: SensorStatusBarProps) {
  const trainerLabel = sensors.simulatorActive
    ? "Simulateur"
    : sensors.trainerName ?? "Tacx Flux 2";

  const hrLabel = sensors.simulatorActive
    ? "FC simulée"
    : sensors.hrName ?? "Polar H10";

  const trainerStateClass = sensors.simulatorActive
    ? "sensor-pill--sim"
    : sensors.trainerConnected
      ? "sensor-pill--connected"
      : sensors.scanning
        ? "sensor-pill--scanning"
        : "sensor-pill--idle";

  const hrStateClass = sensors.simulatorActive
    ? "sensor-pill--sim"
    : sensors.hrConnected
      ? "sensor-pill--connected"
      : sensors.scanning
        ? "sensor-pill--scanning"
        : "sensor-pill--idle";

  return (
    <div className="sensor-bar" aria-label="État des capteurs">
      <div className={`sensor-pill ${trainerStateClass}`}>
        <span className="sensor-dot" aria-hidden="true" />
        <BikeIcon size={16} />
        <span className="sensor-pill-label">{trainerLabel}</span>
      </div>

      <div className={`sensor-pill ${hrStateClass}`}>
        <span className="sensor-dot" aria-hidden="true" />
        <HeartIcon size={15} />
        <span className="sensor-pill-label">{hrLabel}</span>
      </div>

      {!sensors.simulatorActive && (
        <button
          type="button"
          className="btn btn--ghost btn--compact sensor-scan-btn"
          onClick={onScan}
          disabled={sensors.scanning}
          aria-label="Rechercher les capteurs Bluetooth"
        >
          <BluetoothIcon size={15} />
          <span>{sensors.scanning ? "Recherche…" : "Reconnecter"}</span>
        </button>
      )}
    </div>
  );
}
