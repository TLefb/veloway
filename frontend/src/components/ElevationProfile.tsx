import { useId, useState } from "react";
import type { ProfilePreviewPoint, RideSample } from "../types";
import {
  formatDistanceKm,
  formatElevation,
  formatGhostDelta,
  getSlopeColor,
} from "../utils/format";

interface ElevationProfileProps {
  variant: "card" | "cockpit" | "summary";
  points: ProfilePreviewPoint[];
  totalDistanceM: number;
  currentDistanceM?: number;
  ghostDistanceM?: number | null;
  ghostDeltaSec?: number | null;
  samples?: RideSample[];
  className?: string;
  zoomed3km?: boolean;
  onToggleZoom?: () => void;
}

interface ProjectedPoint {
  x: number;
  y: number;
  distM: number;
  altM: number;
  gradePct: number;
}

function downsample<T>(items: T[], maxPoints: number): T[] {
  if (items.length <= maxPoints) {
    return items;
  }
  const result: T[] = [];
  const step = (items.length - 1) / (maxPoints - 1);
  for (let i = 0; i < maxPoints; i += 1) {
    const idx = Math.round(i * step);
    const item = items[idx];
    if (item !== undefined) {
      result.push(item);
    }
  }
  return result;
}

function interpolatePoint(
  points: ProfilePreviewPoint[],
  distM: number
): ProfilePreviewPoint {
  if (points.length === 0) {
    return { distM, altM: 0, gradePct: 0 };
  }
  const first = points[0];
  const last = points[points.length - 1];
  if (!first || !last) {
    return { distM, altM: 0, gradePct: 0 };
  }
  if (distM <= first.distM) {
    return { distM, altM: first.altM, gradePct: first.gradePct };
  }
  if (distM >= last.distM) {
    return { distM, altM: last.altM, gradePct: last.gradePct };
  }
  for (let i = 1; i < points.length; i += 1) {
    const prev = points[i - 1];
    const curr = points[i];
    if (prev && curr && curr.distM >= distM) {
      const span = Math.max(1e-6, curr.distM - prev.distM);
      const t = (distM - prev.distM) / span;
      return {
        distM,
        altM: prev.altM + (curr.altM - prev.altM) * t,
        gradePct: prev.gradePct + (curr.gradePct - prev.gradePct) * t,
      };
    }
  }
  return { distM, altM: last.altM, gradePct: last.gradePct };
}

function interpolateAltitude(
  points: ProfilePreviewPoint[],
  distM: number
): number {
  return interpolatePoint(points, distM).altM;
}

function sliceWindowPoints(
  points: ProfilePreviewPoint[],
  startM: number,
  endM: number
): ProfilePreviewPoint[] {
  const inside = points.filter((p) => p.distM > startM && p.distM < endM);
  return [
    interpolatePoint(points, startM),
    ...inside,
    interpolatePoint(points, endM),
  ];
}

export function ElevationProfile({
  variant,
  points,
  totalDistanceM,
  currentDistanceM = 0,
  ghostDistanceM = null,
  ghostDeltaSec = null,
  samples = [],
  className = "",
  zoomed3km,
  onToggleZoom,
}: ElevationProfileProps) {
  const uid = useId().replace(/:/g, "");
  const [internalZoomed, setInternalZoomed] = useState(false);
  const zoomed = zoomed3km ?? internalZoomed;
  const handleToggleZoom = () => {
    if (onToggleZoom) {
      onToggleZoom();
    } else {
      setInternalZoomed((prev) => !prev);
    }
  };

  const sourcePoints: ProfilePreviewPoint[] =
    points.length >= 2
      ? points
      : samples.length >= 2
        ? samples.map((s) => ({
            distM: s.distanceM,
            altM: s.altitudeM,
            gradePct: s.gradePct,
          }))
        : [
            { distM: 0, altM: 100, gradePct: 0 },
            { distM: Math.max(1000, totalDistanceM), altM: 100, gradePct: 0 },
          ];

  const maxDist = Math.max(
    1,
    totalDistanceM,
    sourcePoints[sourcePoints.length - 1]?.distM ?? 1
  );

  const canZoom = variant === "cockpit" && maxDist > 4000;
  const activeZoom = canZoom && zoomed;

  let viewStart = 0;
  let viewEnd = maxDist;
  if (activeZoom) {
    viewStart = Math.max(0, currentDistanceM - 250);
    viewEnd = Math.min(maxDist, currentDistanceM + 2750);
    if (viewEnd - viewStart < 1500) {
      viewStart = Math.max(0, viewEnd - 3000);
    }
  }
  const viewSpan = Math.max(1, viewEnd - viewStart);

  const windowedSource = activeZoom
    ? sliceWindowPoints(sourcePoints, viewStart, viewEnd)
    : sourcePoints;

  const sampled = downsample(
    windowedSource,
    variant === "card" ? 72 : variant === "cockpit" ? 160 : 180
  );

  const width = variant === "card" ? 360 : variant === "cockpit" ? 1200 : 960;
  const height = variant === "card" ? 92 : variant === "cockpit" ? 108 : 230;
  const padLeft = variant === "summary" ? 44 : 0;
  const padRight = variant === "summary" ? 44 : 0;
  const padTop = variant === "card" ? 14 : variant === "cockpit" ? 20 : 22;
  const padBottom = variant === "summary" ? 28 : 2;
  const plotW = width - padLeft - padRight;
  const plotH = height - padTop - padBottom;

  let minAlt = Infinity;
  let maxAlt = -Infinity;
  for (const pt of sampled) {
    if (pt.altM < minAlt) {
      minAlt = pt.altM;
    }
    if (pt.altM > maxAlt) {
      maxAlt = pt.altM;
    }
  }
  const altSpan = Math.max(25, maxAlt - minAlt);
  const altFloor = minAlt - altSpan * 0.12;
  const altRange = altSpan * 1.2;

  const toX = (distM: number) =>
    padLeft +
    ((Math.min(Math.max(distM, viewStart), viewEnd) - viewStart) / viewSpan) *
      plotW;
  const toY = (altM: number) =>
    padTop + plotH - ((altM - altFloor) / altRange) * plotH;

  const projected: ProjectedPoint[] = sampled.map((pt) => ({
    x: toX(pt.distM),
    y: toY(pt.altM),
    distM: pt.distM,
    altM: pt.altM,
    gradePct: pt.gradePct,
  }));

  const firstPt = projected[0];
  const lastPt = projected[projected.length - 1];
  const baselineY = padTop + plotH;

  const areaPath =
    firstPt && lastPt
      ? `M ${firstPt.x.toFixed(1)} ${baselineY.toFixed(1)} ` +
        projected
          .map((pt) => `L ${pt.x.toFixed(1)} ${pt.y.toFixed(1)}`)
          .join(" ") +
        ` L ${lastPt.x.toFixed(1)} ${baselineY.toFixed(1)} Z`
      : "";

  const riderX = toX(currentDistanceM);
  const riderAlt = interpolateAltitude(sourcePoints, currentDistanceM);
  const riderY = toY(riderAlt);

  const hasGhost =
    ghostDistanceM !== null &&
    variant === "cockpit" &&
    ghostDistanceM >= viewStart &&
    ghostDistanceM <= viewEnd;
  const hasCardStartPin = variant === "card" && currentDistanceM > 0;
  const ghostX = hasGhost ? toX(ghostDistanceM) : 0;
  const ghostAlt = hasGhost
    ? interpolateAltitude(sourcePoints, ghostDistanceM)
    : 0;
  const ghostY = hasGhost ? toY(ghostAlt) : 0;

  const summarySamples =
    variant === "summary" && samples.length >= 2
      ? downsample(samples, 160)
      : [];

  let powerPath = "";
  let hrPath = "";
  let maxPowerVal = 300;
  let maxHrVal = 190;
  let minHrVal = 70;

  if (summarySamples.length >= 2) {
    maxPowerVal = Math.max(
      250,
      ...summarySamples.map((s) => s.powerW)
    );
    const hrValues = summarySamples
      .map((s) => s.heartRateBpm)
      .filter((v): v is number => v !== null);
    if (hrValues.length >= 2) {
      maxHrVal = Math.max(150, ...hrValues);
      minHrVal = Math.min(80, ...hrValues);
    }

    powerPath = summarySamples
      .map((s, idx) => {
        const x = toX(s.distanceM);
        const y = padTop + plotH - (s.powerW / maxPowerVal) * plotH * 0.9;
        return `${idx === 0 ? "M" : "L"} ${x.toFixed(1)} ${y.toFixed(1)}`;
      })
      .join(" ");

    const hrSegments: string[] = [];
    summarySamples.forEach((s) => {
      if (s.heartRateBpm === null) {
        return;
      }
      const x = toX(s.distanceM);
      const hrRatio =
        (s.heartRateBpm - minHrVal) / Math.max(30, maxHrVal - minHrVal);
      const y = padTop + plotH - Math.min(1, Math.max(0, hrRatio)) * plotH * 0.88;
      hrSegments.push(
        `${hrSegments.length === 0 ? "M" : "L"} ${x.toFixed(1)} ${y.toFixed(1)}`
      );
    });
    hrPath = hrSegments.join(" ");
  }

  const ariaLabel = `Profil altimétrique sur ${formatDistanceKm(maxDist)} km, altitude entre ${formatElevation(minAlt)} et ${formatElevation(maxAlt)}`;

  return (
    <div className={`elevation-chart elevation-chart--${variant} ${className}`}>
      {variant === "cockpit" && (ghostDeltaSec !== null || canZoom) && (
        <div className="elevation-cockpit-badges">
          {ghostDeltaSec !== null && (
            <div
              className={`ghost-delta-pill ${
                ghostDeltaSec <= 0
                  ? "ghost-delta-pill--ahead"
                  : "ghost-delta-pill--behind"
              }`}
            >
              <span>Fantôme : {formatGhostDelta(ghostDeltaSec)}</span>
            </div>
          )}
          {canZoom && (
            <button
              type="button"
              className={`elevation-zoom-btn ${
                zoomed ? "elevation-zoom-btn--active" : ""
              }`}
              aria-pressed={zoomed}
              onClick={handleToggleZoom}
            >
              {zoomed ? "Parcours complet" : "Zoom 3 km"}
            </button>
          )}
        </div>
      )}

      <svg
        role="img"
        aria-label={ariaLabel}
        viewBox={`0 0 ${width} ${height}`}
        preserveAspectRatio={variant === "summary" ? "xMidYMid meet" : "none"}
        className="elevation-svg"
      >
        <defs>
          <linearGradient id={`fill-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop
              offset="0%"
              stopColor={variant === "cockpit" ? "#F3F5F7" : "#9AA5B1"}
              stopOpacity={variant === "card" ? 0.24 : 0.18}
            />
            <stop
              offset="100%"
              stopColor="#14171A"
              stopOpacity={variant === "card" ? 0.04 : 0.02}
            />
          </linearGradient>

          <linearGradient id={`done-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#E8B923" stopOpacity="0.32" />
            <stop offset="100%" stopColor="#E8B923" stopOpacity="0.04" />
          </linearGradient>

          {variant === "cockpit" && (
            <clipPath id={`clip-done-${uid}`}>
              <rect
                x={0}
                y={0}
                width={Math.max(0, riderX)}
                height={height}
              />
            </clipPath>
          )}
        </defs>

        {variant === "summary" && (
          <g className="elevation-grid">
            {[0, 0.25, 0.5, 0.75, 1].map((frac) => {
              const y = padTop + plotH * (1 - frac);
              const altVal = Math.round(altFloor + altRange * frac);
              return (
                <g key={frac}>
                  <line
                    x1={padLeft}
                    y1={y}
                    x2={width - padRight}
                    y2={y}
                    stroke="#2B323A"
                    strokeWidth={1}
                    strokeDasharray={frac === 0 ? undefined : "3 4"}
                  />
                  <text
                    x={padLeft - 8}
                    y={y + 4}
                    textAnchor="end"
                    className="elevation-axis-label"
                  >
                    {altVal}
                  </text>
                </g>
              );
            })}

            {[0, 0.25, 0.5, 0.75, 1].map((frac) => {
              const x = padLeft + plotW * frac;
              const km = formatDistanceKm(maxDist * frac, 1);
              return (
                <text
                  key={frac}
                  x={x}
                  y={height - 8}
                  textAnchor={
                    frac === 0 ? "start" : frac === 1 ? "end" : "middle"
                  }
                  className="elevation-axis-label"
                >
                  {km} km
                </text>
              );
            })}
          </g>
        )}

        {areaPath && <path d={areaPath} fill={`url(#fill-${uid})`} />}

        {variant === "cockpit" && areaPath && (
          <path
            d={areaPath}
            fill={`url(#done-${uid})`}
            clipPath={`url(#clip-done-${uid})`}
          />
        )}

        {projected.slice(1).map((pt, idx) => {
          const prev = projected[idx];
          if (!prev) {
            return null;
          }
          const segGrade = (prev.gradePct + pt.gradePct) / 2;
          return (
            <line
              key={idx}
              x1={prev.x}
              y1={prev.y}
              x2={pt.x}
              y2={pt.y}
              stroke={getSlopeColor(segGrade)}
              strokeWidth={variant === "card" ? 2.2 : 2.8}
              strokeLinecap="round"
            />
          );
        })}

        {variant === "summary" && powerPath && (
          <path
            d={powerPath}
            fill="none"
            stroke="#E8B923"
            strokeWidth={2}
            strokeOpacity={0.92}
          />
        )}

        {variant === "summary" && hrPath && (
          <path
            d={hrPath}
            fill="none"
            stroke="#D9423E"
            strokeWidth={1.8}
            strokeOpacity={0.85}
          />
        )}

        {hasGhost && (
          <g>
            <line
              x1={ghostX}
              y1={padTop}
              x2={ghostX}
              y2={baselineY}
              stroke="#9AA5B1"
              strokeWidth={1.5}
              strokeDasharray="4 4"
            />
            <circle
              cx={ghostX}
              cy={ghostY}
              r={5.5}
              fill="#1D2227"
              stroke="#F3F5F7"
              strokeWidth={2}
            />
          </g>
        )}

        {variant === "cockpit" && (
          <g>
            <line
              x1={riderX}
              y1={padTop}
              x2={riderX}
              y2={baselineY}
              stroke="#E8B923"
              strokeWidth={2}
            />
            <circle
              cx={riderX}
              cy={riderY}
              r={7}
              fill="#E8B923"
              stroke="#14171A"
              strokeWidth={2.5}
            />
          </g>
        )}

        {hasCardStartPin && (
          <g>
            <rect
              x={padLeft}
              y={0}
              width={Math.max(0, riderX - padLeft)}
              height={baselineY}
              fill="rgba(20, 23, 26, 0.48)"
            />
            <line
              x1={riderX}
              y1={Math.max(2, padTop - 8)}
              x2={riderX}
              y2={baselineY}
              stroke="#E8B923"
              strokeWidth={2}
            />
            <circle
              cx={riderX}
              cy={riderY}
              r={4.5}
              fill="#E8B923"
              stroke="#14171A"
              strokeWidth={2}
            />
          </g>
        )}
      </svg>

      {variant === "summary" && summarySamples.length >= 2 && (
        <div className="elevation-legend">
          <span className="legend-item">
            <span className="legend-swatch legend-swatch--alt" />
            Altitude (m)
          </span>
          <span className="legend-item">
            <span className="legend-swatch legend-swatch--power" />
            Puissance (W)
          </span>
          {hrPath && (
            <span className="legend-item">
              <span className="legend-swatch legend-swatch--hr" />
              Fréquence cardiaque (bpm)
            </span>
          )}
        </div>
      )}
    </div>
  );
}
