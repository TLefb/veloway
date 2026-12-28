import { useEffect, useRef, useState } from "react";
import { resolveMediaUrl } from "../api/client";
import { formatElevation, formatGrade } from "../utils/format";

interface VideoStageProps {
  videoUrl: string | null;
  routeName: string;
  region: string;
  speedKmh: number;
  gradePct: number;
  altitudeM: number;
  videoTargetSec: number | null;
  videoPlaybackRate: number;
  paused: boolean;
}

export function VideoStage({
  videoUrl,
  routeName,
  region,
  speedKmh,
  gradePct,
  altitudeM,
  videoTargetSec,
  videoPlaybackRate,
  paused,
}: VideoStageProps) {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const smoothedRateRef = useRef<number>(1);
  const lastSeekAtRef = useRef<number>(-Infinity);
  const [hasError, setHasError] = useState(false);
  const [buffering, setBuffering] = useState(true);

  const resolvedSrc = resolveMediaUrl(videoUrl);

  useEffect(() => {
    setHasError(false);
    setBuffering(true);
    smoothedRateRef.current = 1;
    lastSeekAtRef.current = -Infinity;
  }, [resolvedSrc]);

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !resolvedSrc || hasError) {
      return;
    }

    const shouldPause = paused || speedKmh < 0.5;
    let drift = 0;

    if (
      videoTargetSec !== null &&
      Number.isFinite(videoTargetSec) &&
      video.readyState >= 2
    ) {
      const duration = Number.isFinite(video.duration)
        ? video.duration
        : Infinity;
      const clampedTarget = Math.max(0, Math.min(videoTargetSec, duration));
      drift = clampedTarget - video.currentTime;
      const now = performance.now();
      if (
        Math.abs(drift) > 6.0 &&
        !video.seeking &&
        now - lastSeekAtRef.current > 4000
      ) {
        try {
          video.currentTime = clampedTarget;
          lastSeekAtRef.current = now;
          drift = 0;
        } catch {
          return;
        }
      }
    }

    if (shouldPause) {
      if (!video.paused) {
        video.pause();
      }
      return;
    }

    const rawRate =
      Number.isFinite(videoPlaybackRate) && videoPlaybackRate > 0
        ? videoPlaybackRate
        : 1;
    const driftCorrection = Math.max(0.72, Math.min(1.38, 1 + 0.22 * drift));
    const targetRate = Math.min(2.5, Math.max(0.25, rawRate * driftCorrection));
    smoothedRateRef.current =
      smoothedRateRef.current * 0.72 + targetRate * 0.28;
    const finalRate = Math.min(
      2.5,
      Math.max(0.25, smoothedRateRef.current)
    );

    if (Math.abs(video.playbackRate - finalRate) > 0.01) {
      video.playbackRate = finalRate;
    }

    if (video.paused && !video.seeking) {
      void video.play().catch(() => undefined);
    }
  }, [
    resolvedSrc,
    hasError,
    buffering,
    paused,
    speedKmh,
    videoTargetSec,
    videoPlaybackRate,
  ]);

  if (!resolvedSrc || hasError) {
    const roadSpeedDuration =
      paused || speedKmh < 0.5
        ? 0
        : Math.max(0.35, Math.min(3.5, 28 / Math.max(5, speedKmh)));

    return (
      <div className="stage-fallback" aria-label={`Vue route pour ${routeName}`}>
        <div className="stage-sky" />
        <svg
          className="stage-mountains"
          viewBox="0 0 1440 520"
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          <path
            d="M0 360 L180 210 L340 290 L560 120 L760 250 L980 145 L1210 265 L1440 175 L1440 520 L0 520 Z"
            fill="#1B2128"
          />
          <path
            d="M0 400 L240 280 L430 340 L690 215 L910 315 L1160 235 L1440 310 L1440 520 L0 520 Z"
            fill="#161B20"
          />
        </svg>
        <div className="stage-road">
          <div
            className={`stage-road-dashes ${
              roadSpeedDuration > 0 ? "stage-road-dashes--moving" : ""
            }`}
            style={
              roadSpeedDuration > 0
                ? { animationDuration: `${roadSpeedDuration.toFixed(2)}s` }
                : undefined
            }
          />
        </div>
        <div className="stage-fallback-caption">
          <span className="stage-fallback-title">{routeName}</span>
          <span className="stage-fallback-meta">
            {region} — Altitude {formatElevation(altitudeM)} — Pente{" "}
            {formatGrade(gradePct)}
          </span>
        </div>
      </div>
    );
  }

  return (
    <div className="video-stage">
      <video
        ref={videoRef}
        src={resolvedSrc}
        className="video-stage-element"
        muted
        playsInline
        preload="auto"
        onLoadedData={() => setBuffering(false)}
        onCanPlay={() => setBuffering(false)}
        onWaiting={() => setBuffering(true)}
        onPlaying={() => setBuffering(false)}
        onError={() => {
          setBuffering(false);
          setHasError(true);
        }}
      />
      {buffering && (
        <div className="stage-fallback-caption" role="status">
          <span className="stage-fallback-title">{routeName}</span>
          <span className="stage-fallback-meta">
            Chargement du flux vidéo HD…
          </span>
        </div>
      )}
    </div>
  );
}
