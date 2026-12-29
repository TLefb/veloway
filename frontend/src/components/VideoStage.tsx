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

interface YouTubePlayer {
  playVideo(): void;
  pauseVideo(): void;
  mute(): void;
  seekTo(seconds: number, allowSeekAhead?: boolean): void;
  setPlaybackRate(suggestedRate: number): void;
  getPlaybackRate(): number;
  getCurrentTime(): number;
  getDuration(): number;
  getPlayerState(): number;
  unloadModule?(moduleName: string): void;
  destroy(): void;
}

interface YouTubePlayerEvent {
  target: YouTubePlayer;
  data?: number;
}

interface YouTubeNamespace {
  Player: new (
    element: HTMLElement,
    options: {
      width: string | number;
      height: string | number;
      videoId: string;
      playerVars: Record<string, string | number>;
      events: {
        onReady?: (event: YouTubePlayerEvent) => void;
        onStateChange?: (event: YouTubePlayerEvent) => void;
        onError?: (event: YouTubePlayerEvent) => void;
      };
    }
  ) => YouTubePlayer;
}

interface WindowWithYouTube extends Window {
  YT?: YouTubeNamespace;
  onYouTubeIframeAPIReady?: () => void;
}

const YT_RATES = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2] as const;

let ytApiPromise: Promise<YouTubeNamespace> | null = null;

function loadYouTubeIframeApi(): Promise<YouTubeNamespace> {
  if (typeof window === "undefined") {
    return Promise.reject(new Error("YouTube API unavailable"));
  }
  const win = window as WindowWithYouTube;
  if (win.YT?.Player) {
    return Promise.resolve(win.YT);
  }
  if (ytApiPromise) {
    return ytApiPromise;
  }

  ytApiPromise = new Promise<YouTubeNamespace>((resolve, reject) => {
    let settled = false;
    let scriptEl = document.querySelector<HTMLScriptElement>(
      'script[src="https://www.youtube.com/iframe_api"]'
    );

    const fail = (message: string) => {
      if (settled) {
        return;
      }
      settled = true;
      window.clearTimeout(timeoutId);
      scriptEl?.remove();
      ytApiPromise = null;
      reject(new Error(message));
    };

    const timeoutId = window.setTimeout(() => {
      fail("Timed out loading YouTube IFrame API");
    }, 15000);

    const prevReady = win.onYouTubeIframeAPIReady;
    win.onYouTubeIframeAPIReady = () => {
      prevReady?.();
      if (settled) {
        return;
      }
      if (win.YT?.Player) {
        settled = true;
        window.clearTimeout(timeoutId);
        resolve(win.YT);
      } else {
        fail("YouTube IFrame API failed to initialize");
      }
    };

    if (!scriptEl) {
      const script = document.createElement("script");
      script.src = "https://www.youtube.com/iframe_api";
      script.async = true;
      script.onerror = () => {
        script.remove();
        fail("Failed to load YouTube IFrame API");
      };
      scriptEl = script;
      document.head.appendChild(script);
    }
  });

  return ytApiPromise;
}

function parseYouTubeUrl(
  url: string
): { videoId: string; startSec: number } | null {
  const stripped = url.slice("youtube://".length);
  const [rawId = "", query = ""] = stripped.split("?");
  const videoId = rawId.trim().replace(/^\/+|\/+$/g, "");
  if (!videoId) {
    return null;
  }
  const params = new URLSearchParams(query);
  const rawStart = Number(params.get("start") ?? "0");
  const startSec = Number.isFinite(rawStart) && rawStart > 0 ? rawStart : 0;
  return { videoId, startSec };
}

function pickNearestYouTubeRate(targetRate: number): number {
  let bestRate: number = YT_RATES[0];
  let bestDist = Math.abs(targetRate - bestRate);
  for (const rate of YT_RATES) {
    const dist = Math.abs(targetRate - rate);
    if (dist < bestDist) {
      bestDist = dist;
      bestRate = rate;
    }
  }
  return bestRate;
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

interface YouTubeVideoStageProps {
  videoId: string;
  startSec: number;
  routeName: string;
  region: string;
  speedKmh: number;
  gradePct: number;
  altitudeM: number;
  videoTargetSec: number | null;
  videoPlaybackRate: number;
  paused: boolean;
}

function YouTubeVideoStage({
  videoId,
  startSec,
  routeName,
  region,
  speedKmh,
  gradePct,
  altitudeM,
  videoTargetSec,
  videoPlaybackRate,
  paused,
}: YouTubeVideoStageProps) {
  const stageRef = useRef<HTMLDivElement | null>(null);
  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const playerRef = useRef<YouTubePlayer | null>(null);
  const readyRef = useRef(false);
  const hasStartedPlayingRef = useRef(false);
  const lastSeekAtRef = useRef<number>(-Infinity);
  const lastRateChangeAtRef = useRef<number>(-Infinity);
  const activeRateRef = useRef<number>(1);
  const ytStateRef = useRef<number>(-1);
  const ytTimeRef = useRef<number>(startSec);
  const initialTargetSecRef = useRef<number | null>(
    videoTargetSec !== null && Number.isFinite(videoTargetSec)
      ? videoTargetSec
      : null
  );
  if (
    !readyRef.current &&
    videoTargetSec !== null &&
    Number.isFinite(videoTargetSec)
  ) {
    initialTargetSecRef.current = videoTargetSec;
  }

  const [playerReady, setPlayerReady] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [ytState, setYtState] = useState<number>(-1);
  const [hasError, setHasError] = useState(false);

  const shouldPause = paused || speedKmh < 0.5;
  const shouldPauseRef = useRef(shouldPause);
  shouldPauseRef.current = shouldPause;

  const syncStageDataset = () => {
    const stageEl = stageRef.current;
    if (!stageEl) {
      return;
    }
    stageEl.dataset.ytState = String(ytStateRef.current);
    stageEl.dataset.ytTime = ytTimeRef.current.toFixed(2);
    stageEl.dataset.ytRate = activeRateRef.current.toFixed(2);
  };

  useEffect(() => {
    syncStageDataset();
  }, [hasError]);

  useEffect(() => {
    let cancelled = false;
    readyRef.current = false;
    hasStartedPlayingRef.current = false;
    lastSeekAtRef.current = -Infinity;
    lastRateChangeAtRef.current = -Infinity;
    activeRateRef.current = 1;
    ytStateRef.current = -1;
    ytTimeRef.current = Math.max(
      startSec,
      initialTargetSecRef.current ?? startSec
    );
    setPlayerReady(false);
    setPlaying(false);
    setYtState(-1);
    setHasError(false);
    syncStageDataset();

    const mountPlayer = async () => {
      try {
        const yt = await loadYouTubeIframeApi();
        if (cancelled) {
          return;
        }
        const wrapper = wrapperRef.current;
        if (!wrapper) {
          return;
        }
        wrapper.innerHTML = "";
        const hostDiv = document.createElement("div");
        wrapper.appendChild(hostDiv);

        const seededStart = Math.max(
          startSec,
          initialTargetSecRef.current ?? startSec
        );
        const playerVars: Record<string, string | number> = {
          autoplay: 0,
          mute: 1,
          controls: 0,
          rel: 0,
          playsinline: 1,
          disablekb: 1,
          iv_load_policy: 3,
          cc_load_policy: 0,
          fs: 0,
          start: Math.floor(seededStart),
        };
        if (
          typeof window !== "undefined" &&
          window.location.origin &&
          window.location.origin !== "null"
        ) {
          playerVars.origin = window.location.origin;
        }

        const player = new yt.Player(hostDiv, {
          width: "100%",
          height: "100%",
          videoId,
          playerVars,
          events: {
            onReady: (event) => {
              if (cancelled) {
                try {
                  event.target.destroy();
                } catch {
                  return;
                }
                return;
              }
              readyRef.current = true;
              setPlayerReady(true);
              event.target.mute();
              event.target.unloadModule?.("captions");
              event.target.unloadModule?.("cc");
              const targetOnReady = Math.max(
                startSec,
                initialTargetSecRef.current ?? startSec
              );
              if (targetOnReady > Math.floor(seededStart) + 1) {
                try {
                  event.target.seekTo(targetOnReady, true);
                  ytTimeRef.current = targetOnReady;
                  lastSeekAtRef.current = performance.now();
                } catch {
                  undefined;
                }
              }
              if (!shouldPauseRef.current) {
                event.target.playVideo();
              } else {
                event.target.pauseVideo();
              }
            },
            onStateChange: (event) => {
              if (cancelled) {
                return;
              }
              const nextState = typeof event.data === "number" ? event.data : -1;
              if (nextState === 1 && shouldPauseRef.current) {
                try {
                  event.target.pauseVideo();
                } catch {
                  return;
                }
                return;
              }
              ytStateRef.current = nextState;
              setYtState(nextState);
              if (stageRef.current) {
                stageRef.current.dataset.ytState = String(nextState);
              }
              if (
                nextState === 1 &&
                !shouldPauseRef.current &&
                !hasStartedPlayingRef.current
              ) {
                hasStartedPlayingRef.current = true;
                setPlaying(true);
              }
            },
            onError: () => {
              if (cancelled) {
                return;
              }
              setHasError(true);
              setPlaying(false);
            },
          },
        });
        playerRef.current = player;
      } catch {
        if (!cancelled) {
          setHasError(true);
          setPlaying(false);
        }
      }
    };

    void mountPlayer();

    return () => {
      cancelled = true;
      readyRef.current = false;
      const existing = playerRef.current;
      playerRef.current = null;
      if (existing) {
        try {
          existing.destroy();
        } catch {
          return;
        }
      }
      if (wrapperRef.current) {
        wrapperRef.current.innerHTML = "";
      }
    };
  }, [videoId, startSec]);

  useEffect(() => {
    const intervalId = window.setInterval(() => {
      const player = playerRef.current;
      if (!player || !readyRef.current) {
        return;
      }
      try {
        const currentTime = player.getCurrentTime();
        if (Number.isFinite(currentTime)) {
          ytTimeRef.current = currentTime;
        }
        const rate = player.getPlaybackRate();
        if (Number.isFinite(rate) && rate > 0) {
          activeRateRef.current = rate;
        }
        const state = player.getPlayerState();
        if (Number.isFinite(state)) {
          if (ytStateRef.current !== state) {
            setYtState(state);
          }
          ytStateRef.current = state;
          if (shouldPauseRef.current && state === 1) {
            player.pauseVideo();
          } else if (
            state === 1 &&
            !shouldPauseRef.current &&
            !hasStartedPlayingRef.current
          ) {
            hasStartedPlayingRef.current = true;
            setPlaying(true);
          }
        }
        const stageEl = stageRef.current;
        if (stageEl) {
          stageEl.dataset.ytState = String(ytStateRef.current);
          stageEl.dataset.ytTime = ytTimeRef.current.toFixed(2);
          stageEl.dataset.ytRate = activeRateRef.current.toFixed(2);
        }
      } catch {
        return;
      }
    }, 500);

    return () => window.clearInterval(intervalId);
  }, []);

  useEffect(() => {
    const player = playerRef.current;
    if (!player || !readyRef.current || !playerReady || hasError) {
      return;
    }

    let state = ytStateRef.current;
    try {
      const liveState = player.getPlayerState();
      if (Number.isFinite(liveState)) {
        state = liveState;
      }
    } catch {
      return;
    }

    if (shouldPause) {
      if (state === 1 || state === 3) {
        try {
          player.pauseVideo();
        } catch {
          return;
        }
      }
      return;
    }

    let drift = 0;
    const now = performance.now();

    if (videoTargetSec !== null && Number.isFinite(videoTargetSec)) {
      try {
        const currentTime = player.getCurrentTime();
        const duration = player.getDuration();
        const maxTime =
          Number.isFinite(duration) && duration > startSec + 1
            ? duration - 1
            : Infinity;
        const clampedTarget = Math.max(
          startSec,
          Math.min(videoTargetSec, maxTime)
        );
        if (Number.isFinite(currentTime)) {
          drift = clampedTarget - currentTime;
          if (
            hasStartedPlayingRef.current &&
            drift > 15.0 &&
            now - lastSeekAtRef.current > 8000
          ) {
            player.seekTo(clampedTarget, true);
            lastSeekAtRef.current = now;
            drift = 0;
          }
        }
      } catch {
        return;
      }
    }

    const rawRate =
      Number.isFinite(videoPlaybackRate) && videoPlaybackRate > 0
        ? videoPlaybackRate
        : 1;
    const driftCorrection = Math.max(0.5, Math.min(1.5, 1 + 0.08 * drift));
    const minRate = 0.25;
    const targetRate = Math.min(
      2,
      Math.max(minRate, rawRate * driftCorrection)
    );
    const bestRate = pickNearestYouTubeRate(targetRate);
    const activeRate = activeRateRef.current;

    if (
      bestRate !== activeRate &&
      Math.abs(targetRate - activeRate) >= 0.14 &&
      now - lastRateChangeAtRef.current > 1200
    ) {
      try {
        player.setPlaybackRate(bestRate);
        activeRateRef.current = bestRate;
        lastRateChangeAtRef.current = now;
        if (stageRef.current) {
          stageRef.current.dataset.ytRate = bestRate.toFixed(2);
        }
      } catch {
        return;
      }
    }

    if (state === -1 || state === 2 || state === 5) {
      try {
        player.playVideo();
      } catch {
        return;
      }
    }
  }, [
    playerReady,
    hasError,
    shouldPause,
    paused,
    speedKmh,
    startSec,
    videoTargetSec,
    videoPlaybackRate,
  ]);

  if (hasError) {
    return (
      <div
        ref={stageRef}
        className="video-stage"
        data-player-type="youtube"
      >
        <StageFallback
          routeName={routeName}
          region={region}
          speedKmh={speedKmh}
          gradePct={gradePct}
          altitudeM={altitudeM}
          paused={paused}
        />
      </div>
    );
  }

  const cropPausedChrome =
    !playing || paused || speedKmh < 0.5 || ytState === 0;
  const showWaitingPedal =
    !hasError && playerReady && !playing && shouldPause && !paused;
  const showLoading =
    !hasError && !playing && (!playerReady || (!shouldPause && !paused));

  return (
    <div
      ref={stageRef}
      className="video-stage"
      data-player-type="youtube"
    >
      <div
        ref={wrapperRef}
        className={`youtube-stage-wrapper ${
          cropPausedChrome ? "youtube-stage-wrapper--paused" : ""
        }`}
      />
      {showWaitingPedal && (
        <div
          className="stage-fallback-caption"
          role="status"
          data-waiting-pedal="true"
        >
          <span className="stage-fallback-title">{routeName}</span>
          <span className="stage-fallback-meta">Pédalez pour démarrer</span>
        </div>
      )}
      {showLoading && (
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
            Chargement du flux vidéo HD…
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

export const VideoStage = memo(function VideoStage(props: VideoStageProps) {
  const resolvedSrc = resolveMediaUrl(props.videoUrl);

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

  if (resolvedSrc.startsWith("youtube://")) {
    const parsed = parseYouTubeUrl(resolvedSrc);
    if (!parsed) {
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
      <YouTubeVideoStage
        videoId={parsed.videoId}
        startSec={parsed.startSec}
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
