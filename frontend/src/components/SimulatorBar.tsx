import { useId, useState } from "react";
import type { SimulatorInput } from "../types";
import { SlidersIcon } from "./Icons";

interface SimulatorBarProps {
  livePowerW?: number;
  liveCadenceRpm?: number;
  liveHrBpm?: number | null;
  onChangeInput: (input: SimulatorInput) => void;
}

const PRESETS: { label: string; powerW: number; cadenceRpm: number; heartRateBpm: number }[] = [
  { label: "Repos", powerW: 0, cadenceRpm: 0, heartRateBpm: 72 },
  { label: "Endurance 160 W", powerW: 160, cadenceRpm: 84, heartRateBpm: 132 },
  { label: "Seuil 240 W", powerW: 240, cadenceRpm: 88, heartRateBpm: 158 },
  { label: "Sprint 360 W", powerW: 360, cadenceRpm: 98, heartRateBpm: 178 },
];

export function SimulatorBar({
  livePowerW,
  liveCadenceRpm,
  liveHrBpm,
  onChangeInput,
}: SimulatorBarProps) {
  const [expanded, setExpanded] = useState(false);
  const [powerW, setPowerW] = useState(() =>
    typeof livePowerW === "number" && Number.isFinite(livePowerW)
      ? Math.max(0, Math.min(500, Math.round(livePowerW)))
      : 0
  );
  const [cadenceRpm, setCadenceRpm] = useState(() =>
    typeof liveCadenceRpm === "number" && Number.isFinite(liveCadenceRpm)
      ? Math.max(0, Math.min(120, Math.round(liveCadenceRpm)))
      : 0
  );
  const [heartRateBpm, setHeartRateBpm] = useState(() =>
    typeof liveHrBpm === "number" && Number.isFinite(liveHrBpm)
      ? Math.max(55, Math.min(190, Math.round(liveHrBpm)))
      : 120
  );

  const powerId = useId();
  const cadenceId = useId();
  const hrId = useId();

  const applyValues = (nextPower: number, nextCadence: number, nextHr: number) => {
    setPowerW(nextPower);
    setCadenceRpm(nextCadence);
    setHeartRateBpm(nextHr);
    onChangeInput({
      powerW: nextPower,
      cadenceRpm: nextCadence,
      heartRateBpm: nextHr,
    });
  };

  return (
    <aside className="sim-drawer" aria-label="Contrôle du simulateur">
      <div className="sim-drawer-header">
        <span className="sim-drawer-title">
          <SlidersIcon size={15} />
          Simulateur
        </span>
        <button
          type="button"
          className="btn btn--ghost btn--compact"
          onClick={(e) => {
            if (expanded && e.detail > 0) {
              e.currentTarget.blur();
            }
            setExpanded((prev) => !prev);
          }}
          aria-expanded={expanded}
        >
          {expanded ? "Réduire" : "Ouvrir"}
        </button>
      </div>

      {expanded && (
        <div className="sim-drawer-body">
          <div className="sim-presets">
            {PRESETS.map((preset) => (
              <button
                key={preset.label}
                type="button"
                className={`sim-preset-btn ${
                  powerW === preset.powerW ? "sim-preset-btn--active" : ""
                }`}
                onClick={() =>
                  applyValues(preset.powerW, preset.cadenceRpm, preset.heartRateBpm)
                }
              >
                {preset.label}
              </button>
            ))}
          </div>

          <div className="sim-slider-row">
            <div className="sim-slider-label-row">
              <label htmlFor={powerId}>Puissance</label>
              <span className="tabular">{powerW} W</span>
            </div>
            <input
              id={powerId}
              type="range"
              min={0}
              max={500}
              step={5}
              value={powerW}
              onChange={(e) =>
                applyValues(Number(e.target.value), cadenceRpm, heartRateBpm)
              }
            />
          </div>

          <div className="sim-slider-row">
            <div className="sim-slider-label-row">
              <label htmlFor={cadenceId}>Cadence</label>
              <span className="tabular">{cadenceRpm} rpm</span>
            </div>
            <input
              id={cadenceId}
              type="range"
              min={0}
              max={120}
              step={1}
              value={cadenceRpm}
              onChange={(e) =>
                applyValues(powerW, Number(e.target.value), heartRateBpm)
              }
            />
          </div>

          <div className="sim-slider-row">
            <div className="sim-slider-label-row">
              <label htmlFor={hrId}>Fréquence cardiaque</label>
              <span className="tabular">{heartRateBpm} bpm</span>
            </div>
            <input
              id={hrId}
              type="range"
              min={55}
              max={190}
              step={1}
              value={heartRateBpm}
              onChange={(e) =>
                applyValues(powerW, cadenceRpm, Number(e.target.value))
              }
            />
          </div>
        </div>
      )}
    </aside>
  );
}
