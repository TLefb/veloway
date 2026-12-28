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
  distanceM: number;
  gradePct: number;
  altitudeM: number;
  bearingDeg: number;
  paused: boolean;
}

interface LayerState {
  url: string | null;
  key: number;
  exitScale: number;
}

export function StreetViewStage({
  currentPanoUrl,
  nextPanoUrls,
  routeName,
  region,
  distanceM,
  gradePct,
  altitudeM,
  bearingDeg,
  paused,
}: StreetViewStageProps) {
  const [activeSlot, setActiveSlot] = useState<0 | 1>(0);
  const [layers, setLayers] = useState<[LayerState, LayerState]>([
    { url: currentPanoUrl, key: 0, exitScale: 1 },
    { url: null, key: 1, exitScale: 1 },
  ]);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const [reducedMotion, setReducedMotion] = useState<boolean>(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
      : false
  );
  const preloadedRef = useRef<Map<string, HTMLImageElement>>(new Map());
  const counterRef = useRef<number>(2);
  const activeUrlRef = useRef<string | null>(currentPanoUrl);
  const panoStartDistRef = useRef<number>(distanceM);
  const distanceMRef = useRef<number>(distanceM);
  const currentScaleRef = useRef<number>(1);
  distanceMRef.current = distanceM;

  useEffect(() => {
    if (
      typeof window === "undefined" ||
      typeof window.matchMedia !== "function"
    ) {
      return;
    }
    const mediaQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
    setReducedMotion(mediaQuery.matches);
    const handleChange = (event: MediaQueryListEvent) => {
      setReducedMotion(event.matches);
    };
    mediaQuery.addEventListener("change", handleChange);
    return () => {
      mediaQuery.removeEventListener("change", handleChange);
    };
  }, []);

  useEffect(() => {
    for (const url of nextPanoUrls) {
      if (!url || preloadedRef.current.has(url)) {
        continue;
      }
      const img = new Image();
      img.decoding = "async";
      img.src = url;
      preloadedRef.current.set(url, img);
      if (preloadedRef.current.size > 32) {
        const oldestKey = preloadedRef.current.keys().next().value;
        if (oldestKey !== undefined) {
          preloadedRef.current.delete(oldestKey);
        }
      }
    }
  }, [nextPanoUrls]);

  useEffect(() => {
    if (!currentPanoUrl || currentPanoUrl === activeUrlRef.current) {
      return;
    }

    let cancelled = false;

    const activateLayer = () => {
      if (cancelled) {
        return;
      }
      setFailedUrl(null);
      activeUrlRef.current = currentPanoUrl;
      panoStartDistRef.current = distanceMRef.current;
      const outgoingSlot: 0 | 1 = activeSlot;
      const nextSlot: 0 | 1 = activeSlot === 0 ? 1 : 0;
      const nextKey = counterRef.current;
      counterRef.current += 1;
      const frozenScale = currentScaleRef.current;

      setLayers((prev) => {
        const updated: [LayerState, LayerState] = [
          { ...prev[0] },
          { ...prev[1] },
        ];
        updated[outgoingSlot] = {
          ...updated[outgoingSlot],
          exitScale: frozenScale,
        };
        updated[nextSlot] = {
          url: currentPanoUrl,
          key: nextKey,
          exitScale: 1,
        };
        return updated;
      });
      setActiveSlot(nextSlot);
    };

    const cached = preloadedRef.current.get(currentPanoUrl);
    if (cached && cached.complete && cached.naturalWidth > 0) {
      activateLayer();
      return () => {
        cancelled = true;
      };
    }

    const loader = new Image();
    loader.decoding = "async";
    loader.onload = activateLayer;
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

  const progress =
    paused || reducedMotion
      ? 0
      : Math.min(1, Math.max(0, (distanceM - panoStartDistRef.current) / 16));
  const scale = 1 + progress * 0.14;
  currentScaleRef.current = scale;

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
            const layerScale = isActive ? scale : layer.exitScale;
            return (
              <div
                key={layer.key}
                className={`streetview-layer ${
                  isActive ? "streetview-layer--active" : ""
                }`}
                style={{ transform: `scale(${layerScale.toFixed(4)})` }}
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
