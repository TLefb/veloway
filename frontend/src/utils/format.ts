import type { RouteDifficulty, VisualMode } from "../types";

export function formatDistanceKm(meters: number, decimals = 1): string {
  const km = meters / 1000;
  return km.toLocaleString("fr-FR", {
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  });
}

export function formatSpeed(kmh: number): string {
  return kmh.toLocaleString("fr-FR", {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });
}

export function formatGrade(gradePct: number): string {
  const absVal = Math.abs(gradePct);
  const sign = gradePct > 0.05 ? "+" : gradePct < -0.05 ? "-" : "";
  const formatted = absVal.toLocaleString("fr-FR", {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });
  return `${sign}${formatted} %`;
}

export function formatElevation(meters: number): string {
  return `${Math.round(meters).toLocaleString("fr-FR")} m`;
}

export function formatDuration(totalSec: number): string {
  const clamped = Math.max(0, Math.round(totalSec));
  const hours = Math.floor(clamped / 3600);
  const minutes = Math.floor((clamped % 3600) / 60);
  const seconds = clamped % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  if (hours > 0) {
    return `${hours} h ${pad(minutes)}`;
  }
  return `${pad(minutes)}:${pad(seconds)}`;
}

export function formatClock(totalSec: number): string {
  const clamped = Math.max(0, Math.floor(totalSec));
  const hours = Math.floor(clamped / 3600);
  const minutes = Math.floor((clamped % 3600) / 60);
  const seconds = clamped % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  if (hours > 0) {
    return `${hours}:${pad(minutes)}:${pad(seconds)}`;
  }
  return `${pad(minutes)}:${pad(seconds)}`;
}

export function formatMinutesEstimate(minutes: number): string {
  const rounded = Math.max(1, Math.round(minutes));
  if (rounded >= 60) {
    const h = Math.floor(rounded / 60);
    const m = rounded % 60;
    return m > 0 ? `${h} h ${String(m).padStart(2, "0")}` : `${h} h`;
  }
  return `${rounded} min`;
}

export function formatGhostDelta(deltaSec: number): string {
  const abs = Math.round(Math.abs(deltaSec));
  const sign = deltaSec <= 0 ? "-" : "+";
  if (abs >= 60) {
    const mins = Math.floor(abs / 60);
    const secs = abs % 60;
    return `${sign}${mins} min ${String(secs).padStart(2, "0")} s`;
  }
  return `${sign}${abs} s`;
}

export function formatDateFr(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  return date.toLocaleDateString("fr-FR", {
    day: "numeric",
    month: "long",
    year: "numeric",
  });
}

export function formatDifficultyLabel(difficulty: RouteDifficulty): string {
  switch (difficulty) {
    case "plat":
      return "Plat";
    case "vallonne":
      return "Vallonné";
    case "montagne":
      return "Montagne";
  }
}

export function formatVisualModeLabel(mode: VisualMode): string {
  return mode === "video" ? "Vidéo HD" : "Parcours GPS";
}

export function formatRouteLocation(region: string, country: string): string {
  const cleanRegion = region.trim();
  const cleanCountry = country.trim();
  if (!cleanRegion) {
    return cleanCountry;
  }
  if (!cleanCountry || cleanRegion.toLowerCase() === cleanCountry.toLowerCase()) {
    return cleanRegion;
  }
  return `${cleanRegion}, ${cleanCountry}`;
}

export function getSlopeColor(gradePct: number): string {
  if (gradePct >= 10) {
    return "#D9423E";
  }
  if (gradePct >= 6.5) {
    return "#E57A2E";
  }
  if (gradePct >= 3) {
    return "#E8B923";
  }
  return "#4DA37A";
}

export function getHrZoneColor(zone: number | null): string {
  switch (zone) {
    case 1:
      return "#7A8B99";
    case 2:
      return "#4DA37A";
    case 3:
      return "#E8B923";
    case 4:
      return "#E57A2E";
    case 5:
      return "#D9423E";
    default:
      return "#7A8B99";
  }
}

export function formatWattsPerKg(wattsPerKg: number): string {
  const safe = Number.isFinite(wattsPerKg) ? Math.max(0, wattsPerKg) : 0;
  return safe.toLocaleString("fr-FR", {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });
}

export function formatEta(etaSec: number): string {
  const roundedMin = Math.max(1, Math.round(etaSec / 60));
  if (roundedMin >= 60) {
    const hours = Math.floor(roundedMin / 60);
    const mins = roundedMin % 60;
    return mins > 0
      ? `~${hours} h ${String(mins).padStart(2, "0")}`
      : `~${hours} h`;
  }
  return `~${roundedMin} min`;
}

export function formatTotalHoursMinutes(totalSec: number): string {
  const clamped = Math.max(0, Math.round(totalSec));
  const hours = Math.floor(clamped / 3600);
  const minutes = Math.floor((clamped % 3600) / 60);
  if (hours > 0) {
    return `${hours} h ${String(minutes).padStart(2, "0")}`;
  }
  return `${minutes} min`;
}

export function formatCompassHeading(bearingDeg: number): string {
  const dirs = ["N", "NE", "E", "SE", "S", "SO", "O", "NO"];
  const normalized = ((bearingDeg % 360) + 360) % 360;
  const idx = Math.round(normalized / 45) % 8;
  return dirs[idx] ?? "N";
}

export function isValidRemoteDebugUrl(
  rawUrl: string | null | undefined
): boolean {
  const trimmed = (rawUrl ?? "").trim();
  if (!trimmed) {
    return false;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "https:") {
      return parsed.hostname.length > 0;
    }
    if (parsed.protocol === "http:") {
      const host = parsed.hostname.toLowerCase();
      return (
        host === "127.0.0.1" ||
        host === "localhost" ||
        host === "::1" ||
        host === "[::1]"
      );
    }
    return false;
  } catch {
    return false;
  }
}
