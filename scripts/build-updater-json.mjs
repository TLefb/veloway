import fs from "node:fs";
import path from "node:path";

const SEMVER_RE = /^\d+\.\d+\.\d+$/;

function parseArgs(argv) {
  const opts = {};
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (!token.startsWith("--")) {
      throw new Error(`Argument inattendu : ${token}`);
    }
    const key = token.slice(2);
    const value = argv[i + 1];
    if (value === undefined || value.startsWith("--")) {
      throw new Error(`Valeur manquante pour --${key}`);
    }
    opts[key] = value;
    i += 1;
  }
  return opts;
}

function escapeRegExp(str) {
  return str.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function extractChangelogNotes(changelogPath, version) {
  const fallback = `Veloway v${version}`;
  if (!changelogPath || !fs.existsSync(changelogPath)) {
    return fallback;
  }
  const content = fs.readFileSync(changelogPath, "utf8");
  const lines = content.split(/\r?\n/);
  const escaped = escapeRegExp(version);
  const headingRe = new RegExp(`^##\\s+(?:\\[${escaped}\\]|v?${escaped})(?:\\s|$)`, "i");

  let capturing = false;
  const collected = [];
  for (const line of lines) {
    if (!capturing) {
      if (headingRe.test(line.trim())) {
        capturing = true;
      }
      continue;
    }
    if (/^##\s+/.test(line.trim())) {
      break;
    }
    collected.push(line);
  }

  const notes = collected.join("\n").trim();
  return notes.length > 0 ? notes : fallback;
}

function findSignedArtifact(dirPath, suffix, repo, version) {
  if (!dirPath || !fs.existsSync(dirPath)) {
    return null;
  }
  const entries = fs.readdirSync(dirPath).sort();
  const lowerSuffix = suffix.toLowerCase();
  for (const entry of entries) {
    if (!entry.toLowerCase().endsWith(lowerSuffix)) {
      continue;
    }
    const artifactPath = path.join(dirPath, entry);
    const sigPath = path.join(dirPath, `${entry}.sig`);
    if (!fs.statSync(artifactPath).isFile() || !fs.existsSync(sigPath)) {
      continue;
    }
    const signature = fs.readFileSync(sigPath, "utf8").trim();
    if (!signature) {
      throw new Error(`Signature vide : ${sigPath}`);
    }
    const url = `https://github.com/${repo}/releases/download/v${version}/${encodeURIComponent(entry)}`;
    return { signature, url };
  }
  return null;
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  const rawVersion = opts.version;
  const repo = opts.repo;
  const nsisDir = opts["nsis-dir"];
  const msiDir = opts["msi-dir"];
  const changelogPath = opts.changelog;
  const outPath = opts.out;

  if (!rawVersion || !repo || !outPath || (!nsisDir && !msiDir)) {
    console.error(
      "Usage: node scripts/build-updater-json.mjs --version <X.Y.Z> --repo <owner/repo> --nsis-dir <path> [--msi-dir <path>] [--changelog <path>] --out <path>"
    );
    process.exit(1);
  }

  const version = rawVersion.replace(/^v/, "");
  if (!SEMVER_RE.test(version)) {
    throw new Error(`Version SemVer invalide : ${rawVersion}`);
  }

  const nsisArtifact = findSignedArtifact(nsisDir, "-setup.exe", repo, version);
  const msiArtifact = findSignedArtifact(msiDir, ".msi", repo, version);

  if (!nsisArtifact && !msiArtifact) {
    throw new Error(
      `Aucun installeur signé trouvé (NSIS: ${nsisDir ?? "<non défini>"}, MSI: ${msiDir ?? "<non défini>"})`
    );
  }

  const platforms = {};
  if (nsisArtifact) {
    platforms["windows-x86_64"] = nsisArtifact;
    platforms["windows-x86_64-nsis"] = nsisArtifact;
    if (msiArtifact) {
      platforms["windows-x86_64-msi"] = msiArtifact;
    }
  } else if (msiArtifact) {
    platforms["windows-x86_64"] = msiArtifact;
    platforms["windows-x86_64-msi"] = msiArtifact;
  }

  const manifest = {
    version,
    notes: extractChangelogNotes(changelogPath, version),
    pub_date: new Date().toISOString(),
    platforms,
  };

  fs.mkdirSync(path.dirname(path.resolve(outPath)), { recursive: true });
  fs.writeFileSync(outPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(`Manifeste de mise à jour écrit : ${outPath}`);
}

main();
