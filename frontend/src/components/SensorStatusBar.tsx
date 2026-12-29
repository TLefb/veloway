import type { SensorState } from "../types";
import { BikeIcon, BluetoothIcon, HeartIcon } from "./Icons";

interface SensorStatusBarProps {
  sensors: SensorState;
  onOpenSensors: () => void;
}

export function SensorStatusBar({
  sensors,
  onOpenSensors,
}: SensorStatusBarProps) {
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

  const sensorError = !sensors.simulatorActive ? sensors.lastError : null;

  return (
    <div className="sensor-bar" aria-label="État des capteurs">
      <button
        type="button"
        className={`sensor-bar-trigger ${
          sensorError ? "sensor-bar-trigger--error" : ""
        }`}
        onClick={onOpenSensors}
        title={sensorError ?? undefined}
        aria-label={
          sensorError
            ? `Ouvrir les capteurs Bluetooth — erreur : ${sensorError}`
            : "Ouvrir les capteurs Bluetooth"
        }
      >
        <span className={`sensor-pill ${trainerStateClass}`}>
          <span className="sensor-dot" aria-hidden="true" />
          <BikeIcon size={16} />
          <span className="sensor-pill-label">{trainerLabel}</span>
        </span>

        <span className={`sensor-pill ${hrStateClass}`}>
          <span className="sensor-dot" aria-hidden="true" />
          <HeartIcon size={15} />
          <span className="sensor-pill-label">{hrLabel}</span>
        </span>

        {sensorError && (
          <span className="sensor-pill sensor-pill--error" title={sensorError}>
            <span className="sensor-dot" aria-hidden="true" />
            <span className="sensor-pill-label">Erreur BLE</span>
          </span>
        )}

        <span className="sensor-bar-chevron" aria-hidden="true">
          <BluetoothIcon size={15} />
        </span>
      </button>
    </div>
  );
}
