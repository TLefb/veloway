import { memo, useEffect, useRef, useState } from "react";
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

interface StageFallbackProps {
  routeName: string;
  region: string;
  speedKmh: number;
  gradePct: number;
  altitudeM: number;
  paused: boolean;
}

function StageFallback({
  routeName,
  region,
  speedKmh,
  gradePct,
  altitudeM,
  paused,
}: StageFallbackProps) {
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

interface Html5VideoStageProps {
  resolvedSrc: string;
  routeName: string;
  region: string;
  speedKmh: number;
  gradePct: number;
  altitudeM: number;
  videoTargetSec: number | null;
  videoPlaybackRate: number;
  paused: boolean;
}

function canSafelyPlayHtml5Video(video: HTMLVideoElement): boolean {
  return (
    !video.ended &&
    (!Number.isFinite(video.duration) ||
      video.currentTime < video.duration - 0.3)
  );
}

function Html5VideoStage({
  resolvedSrc,
  routeName,
  region,
  speedKmh,
  gradePct,
  altitudeM,
  videoTargetSec,
  videoPlaybackRate,
  paused,
}: Html5VideoStageProps) {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const smoothedRateRef = useRef<number>(1);
  const lastSeekAtRef = useRef<number>(-Infinity);
  const lastRateUpdateAtRef = useRef<number>(-Infinity);
  const initialSeekDoneRef = useRef<boolean>(false);
  const wasPausedRef = useRef<boolean>(false);
  const retryCountRef = useRef<number>(0);
  const [hasError, setHasError] = useState(false);
  const [buffering, setBuffering] = useState(true);
  const [metadataReady, setMetadataReady] = useState(false);

  const shouldPause = paused || speedKmh < 0.5;
  const shouldPauseRef = useRef(shouldPause);
  shouldPauseRef.current = shouldPause;

  useEffect(() => {
    setHasError(false);
    setBuffering(!shouldPauseRef.current);
    setMetadataReady(false);
    smoothedRateRef.current = 1;
    lastSeekAtRef.current = -Infinity;
    lastRateUpdateAtRef.current = -Infinity;
    initialSeekDoneRef.current = false;
    wasPausedRef.current = false;
    retryCountRef.current = 0;
  }, [resolvedSrc]);

  useEffect(() => {
    if (shouldPause) {
      setBuffering(false);
    }
  }, [shouldPause]);

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !resolvedSrc || hasError) {
      return;
    }

    const now = performance.now();
    let drift = 0;

    if (
      videoTargetSec !== null &&
      Number.isFinite(videoTargetSec) &&
      video.readyState >= 1
    ) {
      const duration = video.duration;
      const maxClamped =
        Number.isFinite(duration) && duration > 0.7
          ? Math.min(videoTargetSec, duration - 0.35)
          : videoTargetSec;
      const clampedTarget = Math.max(0, maxClamped);
      drift = clampedTarget - video.currentTime;
      if (!initialSeekDoneRef.current) {
        if (!video.seeking) {
          initialSeekDoneRef.current = true;
          if (Math.abs(clampedTarget - video.currentTime) > 0.5) {
            try {
              video.currentTime = clampedTarget;
              lastSeekAtRef.current = now;
              drift = 0;
            } catch {
              return;
            }
          }
        }
      } else if (
        video.readyState >= 2 &&
        drift > 10.0 &&
        !video.seeking &&
        now - lastSeekAtRef.current > 6000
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
      wasPausedRef.current = true;
      if (!video.paused) {
        video.pause();
      }
      return;
    }

    const rawRate =
      Number.isFinite(videoPlaybackRate) && videoPlaybackRate > 0
        ? videoPlaybackRate
        : 1;
    const driftCorrection = Math.max(0.55, Math.min(1.45, 1 + 0.1 * drift));
    const targetRate = Math.min(2.2, Math.max(0.25, rawRate * driftCorrection));
    if (wasPausedRef.current) {
      smoothedRateRef.current = targetRate;
      wasPausedRef.current = false;
      lastRateUpdateAtRef.current = -Infinity;
    } else {
      smoothedRateRef.current =
        smoothedRateRef.current * 0.6 + targetRate * 0.4;
    }
    const finalRate = Math.min(2.2, Math.max(0.25, smoothedRateRef.current));

    if (
      Math.abs(video.playbackRate - finalRate) > 0.025 &&
      now - lastRateUpdateAtRef.current >= 200
    ) {
      video.playbackRate = finalRate;
      lastRateUpdateAtRef.current = now;
    }

    const awaitingInitialSeek =
      videoTargetSec !== null &&
      Number.isFinite(videoTargetSec) &&
      !initialSeekDoneRef.current;

    if (
      video.paused &&
      !video.seeking &&
      !awaitingInitialSeek &&
      canSafelyPlayHtml5Video(video)
    ) {
      void video.play().catch(() => undefined);
    }
  }, [
    resolvedSrc,
    hasError,
    buffering,
    metadataReady,
    shouldPause,
    paused,
    speedKmh,
    videoTargetSec,
    videoPlaybackRate,
  ]);

  if (hasError) {
    return (
      <StageFallback
        routeName={routeName}
        region={region}
        speedKmh={speedKmh}
        gradePct={gradePct}
        altitudeM={altitudeM}
        paused={paused}
      />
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
        onLoadedMetadata={() => setMetadataReady(true)}
        onLoadedData={() => {
          setMetadataReady(true);
          setBuffering(false);
        }}
        onCanPlay={() => {
          setMetadataReady(true);
          setBuffering(false);
        }}
        onSeeked={() => {
          setBuffering(false);
          const video = videoRef.current;
          if (
            video &&
            !shouldPauseRef.current &&
            video.paused &&
            canSafelyPlayHtml5Video(video)
          ) {
            void video.play().catch(() => undefined);
          }
        }}
        onWaiting={() => {
          if (!shouldPauseRef.current) {
            setBuffering(true);
          }
        }}
        onPlaying={() => {
          setBuffering(false);
          if (shouldPauseRef.current) {
            videoRef.current?.pause();
          }
        }}
        onError={() => {
          const video = videoRef.current;
          if (video && retryCountRef.current < 1) {
            retryCountRef.current += 1;
            initialSeekDoneRef.current = false;
            setMetadataReady(false);
            setBuffering(!shouldPauseRef.current);
            video.load();
            return;
          }
          setBuffering(false);
          setHasError(true);
        }}
      />
      {buffering && (
        <div className="stage-fallback-caption" role="status">
          <span className="stage-fallback-title">{routeName}</span>
          <span className="stage-fallback-meta">
            Chargement de la vidéo…
          </span>
        </div>
      )}
      {!buffering && !hasError && !paused && speedKmh < 0.5 && (
        <div
          className="stage-fallback-caption"
          role="status"
          data-waiting-pedal="true"
        >
          <span className="stage-fallback-title">{routeName}</span>
          <span className="stage-fallback-meta">Pédalez pour démarrer</span>
        </div>
      )}
    </div>
  );
}

function isLocalVideoUrl(url: string): boolean {
  return (
    url.startsWith("/media/") ||
    url.startsWith("http://127.0.0.1:") ||
    url.startsWith("http://localhost:") ||
    url.startsWith("asset://") ||
    url.startsWith("https://asset.localhost/") ||
    url.startsWith("http://asset.localhost/")
  );
}

export const VideoStage = memo(function VideoStage(props: VideoStageProps) {
  const candidateSrc = resolveMediaUrl(props.videoUrl);
  const resolvedSrc =
    candidateSrc && isLocalVideoUrl(candidateSrc) ? candidateSrc : null;

  if (!resolvedSrc) {
    return (
      <StageFallback
        routeName={props.routeName}
        region={props.region}
        speedKmh={props.speedKmh}
        gradePct={props.gradePct}
        altitudeM={props.altitudeM}
        paused={props.paused}
      />
    );
  }

  return (
    <Html5VideoStage
      resolvedSrc={resolvedSrc}
      routeName={props.routeName}
      region={props.region}
      speedKmh={props.speedKmh}
      gradePct={props.gradePct}
      altitudeM={props.altitudeM}
      videoTargetSec={props.videoTargetSec}
      videoPlaybackRate={props.videoPlaybackRate}
      paused={props.paused}
    />
  );
});
