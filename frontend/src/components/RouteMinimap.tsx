import { useMemo, useState } from "react";
import type { RoutePoint } from "../types";
import { MapIcon } from "./Icons";

interface RouteMinimapProps {
  points: RoutePoint[];
  riderLat: number;
  riderLon: number;
  bearingDeg: number;
  distanceM: number;
  ghostDistanceM: number | null;
}

const TILE_SIZE = 256;
const MIN_ZOOM = 12;
const MAX_ZOOM = 16;

function projectWebMercator(lat: number, lon: number, zoom: number): [number, number] {
  const clampedLat = Math.max(-85.0511, Math.min(85.0511, lat));
  const scale = TILE_SIZE * Math.pow(2, zoom);
  const x = ((lon + 180) / 360) * scale;
  const sinLat = Math.sin((clampedLat * Math.PI) / 180);
  const y = (0.5 - Math.log((1 + sinLat) / (1 - sinLat)) / (4 * Math.PI)) * scale;
  return [x, y];
}

function interpolateLatLonAtDistance(
  points: RoutePoint[],
  distM: number
): [number, number] | null {
  const first = points[0];
  const last = points[points.length - 1];
  if (!first || !last) {
    return null;
  }
  if (distM <= first.distM) {
    return [first.lat, first.lon];
  }
  if (distM >= last.distM) {
    return [last.lat, last.lon];
  }
  let lo = 0;
  let hi = points.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    const midPt = points[mid];
    if (midPt && midPt.distM <= distM) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  const p0 = points[lo];
  const p1 = points[hi];
  if (!p0 || !p1) {
    return [first.lat, first.lon];
  }
  const span = p1.distM - p0.distM;
  const t = span > 1e-6 ? (distM - p0.distM) / span : 0;
  return [p0.lat + (p1.lat - p0.lat) * t, p0.lon + (p1.lon - p0.lon) * t];
}

export function RouteMinimap({
  points,
  riderLat,
  riderLon,
  bearingDeg,
  distanceM,
  ghostDistanceM,
}: RouteMinimapProps) {
  const [visible, setVisible] = useState(true);
  const [expanded, setExpanded] = useState(false);
  const [zoom, setZoom] = useState(14);
  const [mapStyle, setMapStyle] = useState<"street" | "satellite">("street");
  const [useOsmFallback, setUseOsmFallback] = useState(false);

  const hasValidCoords = useMemo(() => {
    if (Math.abs(riderLat) > 0.001 || Math.abs(riderLon) > 0.001) {
      return true;
    }
    return points.some((p) => Math.abs(p.lat) > 0.001 || Math.abs(p.lon) > 0.001);
  }, [points, riderLat, riderLon]);

  const sampledRoute = useMemo(() => {
    if (points.length <= 450) {
      return points;
    }
    const step = Math.max(1, Math.floor(points.length / 450));
    const reduced: RoutePoint[] = [];
    for (let i = 0; i < points.length; i += step) {
      const pt = points[i];
      if (pt) {
        reduced.push(pt);
      }
    }
    const last = points[points.length - 1];
    if (last && reduced[reduced.length - 1] !== last) {
      reduced.push(last);
    }
    return reduced;
  }, [points]);

  if (!hasValidCoords) {
    return null;
  }

  if (!visible) {
    return (
      <div className="minimap-collapsed">
        <button
          type="button"
          className="minimap-pill-btn"
          onClick={() => setVisible(true)}
        >
          <MapIcon size={15} />
          <span>Carte</span>
        </button>
      </div>
    );
  }

  const width = expanded ? 344 : 244;
  const height = expanded ? 236 : 168;
  const centerLat =
    Math.abs(riderLat) > 0.001 || Math.abs(riderLon) > 0.001
      ? riderLat
      : sampledRoute[0]?.lat ?? 0;
  const centerLon =
    Math.abs(riderLat) > 0.001 || Math.abs(riderLon) > 0.001
      ? riderLon
      : sampledRoute[0]?.lon ?? 0;

  const [cx, cy] = projectWebMercator(centerLat, centerLon, zoom);
  const originX = cx - width / 2;
  const originY = cy - height / 2;
  const maxTile = Math.pow(2, zoom);

  const minTx = Math.floor(originX / TILE_SIZE);
  const maxTx = Math.floor((originX + width) / TILE_SIZE);
  const minTy = Math.floor(originY / TILE_SIZE);
  const maxTy = Math.floor((originY + height) / TILE_SIZE);

  const tiles: { key: string; url: string; left: number; top: number }[] = [];
  for (let ty = minTy; ty <= maxTy; ty += 1) {
    if (ty < 0 || ty >= maxTile) {
      continue;
    }
    for (let tx = minTx; tx <= maxTx; tx += 1) {
      const wrappedTx = ((tx % maxTile) + maxTile) % maxTile;
      const url = useOsmFallback
        ? `https://tile.openstreetmap.org/${zoom}/${wrappedTx}/${ty}.png`
        : mapStyle === "satellite"
          ? `https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/${zoom}/${ty}/${wrappedTx}`
          : `https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/${zoom}/${ty}/${wrappedTx}`;
      tiles.push({
        key: `${zoom}-${wrappedTx}-${ty}-${useOsmFallback ? "osm" : mapStyle}`,
        url,
        left: tx * TILE_SIZE - originX,
        top: ty * TILE_SIZE - originY,
      });
    }
  }

  const fullPathParts: string[] = [];
  const donePathParts: string[] = [];
  for (const pt of sampledRoute) {
    const [px, py] = projectWebMercator(pt.lat, pt.lon, zoom);
    const sx = (px - originX).toFixed(1);
    const sy = (py - originY).toFixed(1);
    fullPathParts.push(`${sx},${sy}`);
    if (pt.distM <= distanceM) {
      donePathParts.push(`${sx},${sy}`);
    }
  }

  let ghostScreen: [number, number] | null = null;
  if (ghostDistanceM !== null) {
    const ghostCoord = interpolateLatLonAtDistance(points, ghostDistanceM);
    if (ghostCoord) {
      const [gx, gy] = projectWebMercator(ghostCoord[0], ghostCoord[1], zoom);
      ghostScreen = [gx - originX, gy - originY];
    }
  }

  const startCoord = sampledRoute[0];
  const endCoord = sampledRoute[sampledRoute.length - 1];
  const startScreen = startCoord
    ? (() => {
        const [x, y] = projectWebMercator(startCoord.lat, startCoord.lon, zoom);
        return [x - originX, y - originY];
      })()
    : null;
  const endScreen = endCoord
    ? (() => {
        const [x, y] = projectWebMercator(endCoord.lat, endCoord.lon, zoom);
        return [x - originX, y - originY];
      })()
    : null;

  const normalizedHeading = ((bearingDeg % 360) + 360) % 360;

  return (
    <aside
      className={`minimap-widget ${expanded ? "minimap-widget--expanded" : ""}`}
      aria-label="Carte du parcours"
    >
      <div className="minimap-viewport" style={{ width, height }}>
        <div className="minimap-tiles" aria-hidden="true">
          {tiles.map((tile) => (
            <img
              key={tile.key}
              src={tile.url}
              alt=""
              className="minimap-tile"
              style={{
                transform: `translate3d(${Math.round(tile.left)}px, ${Math.round(tile.top)}px, 0)`,
              }}
              draggable={false}
              onError={() => {
                if (!useOsmFallback) {
                  setUseOsmFallback(true);
                }
              }}
            />
          ))}
        </div>

        <svg
          className="minimap-overlay"
          viewBox={`0 0 ${width} ${height}`}
          width={width}
          height={height}
          aria-hidden="true"
        >
          {fullPathParts.length >= 2 && (
            <>
              <polyline
                points={fullPathParts.join(" ")}
                fill="none"
                stroke="#14171A"
                strokeWidth="6"
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeOpacity="0.65"
              />
              <polyline
                points={fullPathParts.join(" ")}
                fill="none"
                stroke="#2563EB"
                strokeWidth="3.5"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </>
          )}

          {donePathParts.length >= 2 && (
            <polyline
              points={donePathParts.join(" ")}
              fill="none"
              stroke="#E8B923"
              strokeWidth="3.8"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          )}

          {startScreen && (
            <circle
              cx={startScreen[0]}
              cy={startScreen[1]}
              r="4.5"
              fill="#4DA37A"
              stroke="#FFFFFF"
              strokeWidth="1.5"
            />
          )}

          {endScreen && (
            <circle
              cx={endScreen[0]}
              cy={endScreen[1]}
              r="5"
              fill="#D9423E"
              stroke="#FFFFFF"
              strokeWidth="1.5"
            />
          )}

          {ghostScreen && (
            <circle
              cx={ghostScreen[0]}
              cy={ghostScreen[1]}
              r="5.5"
              fill="#14171A"
              stroke="#E8B923"
              strokeWidth="2.2"
            />
          )}

          <g transform={`translate(${width / 2}, ${height / 2}) rotate(${normalizedHeading.toFixed(1)})`}>
            <path
              d="M 0 -22 L -11 -4 A 12 12 0 0 1 11 -4 Z"
              fill="#2563EB"
              fillOpacity="0.34"
            />
            <circle cx="0" cy="0" r="7.5" fill="#FFFFFF" />
            <circle cx="0" cy="0" r="5" fill="#2563EB" />
          </g>
        </svg>

        <div className="minimap-controls">
          <button
            type="button"
            className="minimap-ctrl-btn"
            aria-label="Zoomer sur la carte"
            disabled={zoom >= MAX_ZOOM}
            onClick={() => setZoom((z) => Math.min(MAX_ZOOM, z + 1))}
          >
            +
          </button>
          <button
            type="button"
            className="minimap-ctrl-btn"
            aria-label="Dézoomer sur la carte"
            disabled={zoom <= MIN_ZOOM}
            onClick={() => setZoom((z) => Math.max(MIN_ZOOM, z - 1))}
          >
            −
          </button>
          <button
            type="button"
            className="minimap-ctrl-btn minimap-ctrl-btn--wide"
            onClick={() =>
              setMapStyle((prev) => (prev === "street" ? "satellite" : "street"))
            }
          >
            {mapStyle === "street" ? "Satellite" : "Plan"}
          </button>
          <button
            type="button"
            className="minimap-ctrl-btn minimap-ctrl-btn--wide"
            onClick={() => setExpanded((prev) => !prev)}
          >
            {expanded ? "Réduire" : "Agrandir"}
          </button>
          <button
            type="button"
            className="minimap-ctrl-btn"
            aria-label="Masquer la carte"
            onClick={() => setVisible(false)}
          >
            ×
          </button>
        </div>

        <span className="minimap-attribution">
          {useOsmFallback ? "© OpenStreetMap" : "© Esri · OpenStreetMap"}
        </span>
      </div>
    </aside>
  );
}
