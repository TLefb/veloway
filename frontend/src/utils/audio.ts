type AudioContextCtor = typeof AudioContext;

function getAudioContextCtor(): AudioContextCtor | null {
  if (typeof window === "undefined") {
    return null;
  }
  const win = window as unknown as {
    AudioContext?: AudioContextCtor;
    webkitAudioContext?: AudioContextCtor;
  };
  return win.AudioContext ?? win.webkitAudioContext ?? null;
}

function playNotes(notes: { freq: number; delaySec: number; durationSec: number }[]): void {
  const Ctor = getAudioContextCtor();
  if (!Ctor) {
    return;
  }
  try {
    const ctx = new Ctor();
    const startAt = ctx.currentTime + 0.02;
    for (const note of notes) {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "triangle";
      osc.frequency.setValueAtTime(note.freq, startAt + note.delaySec);

      gain.gain.setValueAtTime(0.0001, startAt + note.delaySec);
      gain.gain.exponentialRampToValueAtTime(
        0.1,
        startAt + note.delaySec + 0.025
      );
      gain.gain.exponentialRampToValueAtTime(
        0.0001,
        startAt + note.delaySec + note.durationSec
      );

      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(startAt + note.delaySec);
      osc.stop(startAt + note.delaySec + note.durationSec + 0.02);
    }

    const lastEndMs =
      Math.max(...notes.map((n) => n.delaySec + n.durationSec)) * 1000 + 250;
    window.setTimeout(() => {
      void ctx.close().catch(() => undefined);
    }, lastEndMs);
  } catch {
    return;
  }
}

export function playMilestoneChime(): void {
  playNotes([
    { freq: 523.25, delaySec: 0, durationSec: 0.18 },
    { freq: 783.99, delaySec: 0.14, durationSec: 0.26 },
  ]);
}

export function playFinishChime(): void {
  playNotes([
    { freq: 523.25, delaySec: 0, durationSec: 0.2 },
    { freq: 659.25, delaySec: 0.14, durationSec: 0.22 },
    { freq: 783.99, delaySec: 0.28, durationSec: 0.42 },
  ]);
}
