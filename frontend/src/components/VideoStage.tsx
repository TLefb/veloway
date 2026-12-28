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
  const [hasError, setHasError] = useState(false);

  const resolvedSrc = resolveMediaUrl(videoUrl);

  useEffect(() => {
    setHasError(false);
    smoothedRateRef.current = 1;
  }, [resolvedSrc]);

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !resolvedSrc || hasError) {
      return;
    }

    const shouldPause = paused || speedKmh < 0.5;

    if (videoTargetSec !== null && Number.isFinite(videoTargetSec)) {
      const duration = Number.isFinite(video.duration)
        ? video.duration
        : Infinity;
      const clampedTarget = Math.max(0, Math.min(videoTargetSec, duration));
      const drift = Math.abs(video.currentTime - clampedTarget);
      if (drift > 0.65 && video.readyState >= 1) {
        try {
          video.currentTime = clampedTarget;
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
    const clampedRate = Math.min(2.5, Math.max(0.25, rawRate));
    smoothedRateRef.current =
      smoothedRateRef.current * 0.72 + clampedRate * 0.28;
    const finalRate = Math.min(
      2.5,
      Math.max(0.25, smoothedRateRef.current)
    );

    if (Math.abs(video.playbackRate - finalRate) > 0.02) {
      video.playbackRate = finalRate;
    }

    if (video.paused) {
      void video.play().catch(() => undefined);
    }
  }, [
    resolvedSrc,
    hasError,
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
        onError={() => setHasError(true)}
      />
    </div>
  );
}
