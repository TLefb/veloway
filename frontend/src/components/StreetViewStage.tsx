import { useEffect, useRef, useState } from "react";
import {
  formatCompassHeading,
  formatElevation,
  formatGrade,
} from "../utils/format";
import { MountainIcon } from "./Icons";

interface StreetViewStageProps {
  currentPanoUrl: string | null;
  nextPanoUrls: string[];
  routeName: string;
  region: string;
  speedKmh: number;
  gradePct: number;
  altitudeM: number;
  bearingDeg: number;
  paused: boolean;
}

interface LayerState {
  url: string | null;
  key: number;
}

export function StreetViewStage({
  currentPanoUrl,
  nextPanoUrls,
  routeName,
  region,
  speedKmh,
  gradePct,
  altitudeM,
  bearingDeg,
  paused,
}: StreetViewStageProps) {
  const [activeSlot, setActiveSlot] = useState<0 | 1>(0);
  const [layers, setLayers] = useState<[LayerState, LayerState]>([
    { url: currentPanoUrl, key: 0 },
    { url: null, key: 1 },
  ]);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const preloadedRef = useRef<Set<string>>(new Set());
  const counterRef = useRef<number>(2);
  const activeUrlRef = useRef<string | null>(currentPanoUrl);

  useEffect(() => {
    for (const url of nextPanoUrls) {
      if (!url || preloadedRef.current.has(url)) {
        continue;
      }
      const img = new Image();
      img.src = url;
      preloadedRef.current.add(url);
    }
  }, [nextPanoUrls]);

  useEffect(() => {
    if (!currentPanoUrl || currentPanoUrl === activeUrlRef.current) {
      return;
    }

    let cancelled = false;
    const loader = new Image();

    loader.onload = () => {
      if (cancelled) {
        return;
      }
      setFailedUrl(null);
      activeUrlRef.current = currentPanoUrl;
      const nextSlot: 0 | 1 = activeSlot === 0 ? 1 : 0;
      const nextKey = counterRef.current;
      counterRef.current += 1;

      setLayers((prev) => {
        const updated: [LayerState, LayerState] = [prev[0], prev[1]];
        updated[nextSlot] = { url: currentPanoUrl, key: nextKey };
        return updated;
      });
      setActiveSlot(nextSlot);
    };

    loader.onerror = () => {
      if (!cancelled) {
        setFailedUrl(currentPanoUrl);
      }
    };

    loader.src = currentPanoUrl;

    return () => {
      cancelled = true;
    };
  }, [currentPanoUrl, activeSlot]);

  const isMoving = !paused && speedKmh >= 1;
  const kenBurnsDuration = isMoving
    ? Math.max(4, Math.min(18, 260 / Math.max(8, speedKmh)))
    : 0;

  const hasValidImage =
    Boolean(layers[0].url || layers[1].url) && failedUrl !== currentPanoUrl;

  return (
    <div className="streetview-stage">
      {hasValidImage ? (
        <>
          {[0, 1].map((slotIndex) => {
            const layer = layers[slotIndex as 0 | 1];
            const isActive = activeSlot === slotIndex;
            if (!layer.url) {
              return null;
            }
            return (
              <div
                key={layer.key}
                className={`streetview-layer ${
                  isActive ? "streetview-layer--active" : ""
                } ${isActive && isMoving ? "streetview-layer--moving" : ""}`}
                style={
                  isActive && kenBurnsDuration > 0
                    ? { animationDuration: `${kenBurnsDuration.toFixed(1)}s` }
                    : undefined
                }
              >
                <img
                  src={layer.url}
                  alt=""
                  className="streetview-image"
                  draggable={false}
                />
              </div>
            );
          })}
          <div className="streetview-vignette" aria-hidden="true" />
        </>
      ) : (
        <div className="stage-fallback">
          <div className="stage-sky" />
          <svg
            className="stage-mountains"
            viewBox="0 0 1440 520"
            preserveAspectRatio="none"
            aria-hidden="true"
          >
            <path
              d="M0 370 L210 230 L420 300 L640 150 L870 265 L1100 175 L1310 275 L1440 210 L1440 520 L0 520 Z"
              fill="#1C232A"
            />
            <path
              d="M0 415 L290 305 L530 355 L780 240 L1020 330 L1270 250 L1440 320 L1440 520 L0 520 Z"
              fill="#161C22"
            />
          </svg>
          <div className="stage-fallback-caption">
            <span className="stage-fallback-title">{routeName}</span>
            <span className="stage-fallback-meta">
              {region} — Vue panoramique en attente sur ce tronçon (
              {formatGrade(gradePct)})
            </span>
          </div>
        </div>
      )}

      <div className="streetview-hud-badge">
        <MountainIcon size={15} />
        <span className="tabular">{formatElevation(altitudeM)}</span>
        <span className="streetview-hud-divider" aria-hidden="true" />
        <span className="tabular">
          Cap {formatCompassHeading(bearingDeg)} ({Math.round(((bearingDeg % 360) + 360) % 360)}°)
        </span>
      </div>
    </div>
  );
}
