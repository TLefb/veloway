import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SEMVER_RE = /^\d+\.\d+\.\d+$/;
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const TARGETS = [
  {
    label: "Cargo.toml",
    relPath: "Cargo.toml",
    kind: "toml",
    section: "workspace.package",
  },
  {
    label: "src-tauri/Cargo.toml",
    relPath: "src-tauri/Cargo.toml",
    kind: "toml",
    section: "package",
  },
  {
    label: "src-tauri/tauri.conf.json",
    relPath: "src-tauri/tauri.conf.json",
    kind: "json",
  },
  {
    label: "frontend/package.json",
    relPath: "frontend/package.json",
    kind: "json",
  },
];

function readTomlSectionVersion(content, section) {
  const lines = content.split(/\r?\n/);
  const header = `[${section}]`;
  let inSection = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
      inSection = trimmed === header;
      continue;
    }
    if (inSection) {
      const match = line.match(/^\s*version\s*=\s*"([^"]+)"\s*$/);
      if (match) {
        return match[1];
      }
    }
  }
  return null;
}

function writeTomlSectionVersion(content, section, nextVersion) {
  const eol = content.includes("\r\n") ? "\r\n" : "\n";
  const lines = content.split(/\r?\n/);
  const header = `[${section}]`;
  let inSection = false;
  let replaced = false;

  const updated = lines.map((line) => {
    const trimmed = line.trim();
    if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
      inSection = trimmed === header;
      return line;
    }
    if (inSection && !replaced) {
      const match = line.match(/^(\s*version\s*=\s*")([^"]+)("\s*)$/);
      if (match) {
        replaced = true;
        return `${match[1]}${nextVersion}${match[3]}`;
      }
    }
    return line;
  });

  if (!replaced) {
    throw new Error(`Impossible de trouver version dans [${section}]`);
  }
  return updated.join(eol);
}

function readTargetVersion(target) {
  const fullPath = path.join(REPO_ROOT, target.relPath);
  if (!fs.existsSync(fullPath)) {
    return null;
  }
  const raw = fs.readFileSync(fullPath, "utf8");
  if (target.kind === "toml") {
    return readTomlSectionVersion(raw, target.section);
  }
  const parsed = JSON.parse(raw);
  return typeof parsed.version === "string" ? parsed.version : null;
}

function writeTargetVersion(target, nextVersion) {
  const fullPath = path.join(REPO_ROOT, target.relPath);
  const raw = fs.readFileSync(fullPath, "utf8");
  if (target.kind === "toml") {
    const updated = writeTomlSectionVersion(raw, target.section, nextVersion);
    fs.writeFileSync(fullPath, updated, "utf8");
    return;
  }
  const parsed = JSON.parse(raw);
  parsed.version = nextVersion;
  const trailingNewline = raw.endsWith("\n") ? "\n" : "";
  fs.writeFileSync(fullPath, `${JSON.stringify(parsed, null, 2)}${trailingNewline}`, "utf8");
}

function bumpSemver(current, kind) {
  const [major, minor, patch] = current.split(".").map(Number);
  if (kind === "major") {
    return `${major + 1}.0.0`;
  }
  if (kind === "minor") {
    return `${major}.${minor + 1}.0`;
  }
  if (kind === "patch") {
    return `${major}.${minor}.${patch + 1}`;
  }
  throw new Error(`Type d'incrément inconnu : ${kind}`);
}

function printUsage() {
  console.error("Usage: node scripts/bump-version.mjs (--check | <X.Y.Z | patch | minor | major>)");
}

function checkSync() {
  const entries = TARGETS.map((target) => ({
    label: target.label,
    version: readTargetVersion(target),
  }));

  const errors = [];
  for (const entry of entries) {
    if (!entry.version) {
      errors.push(`- ${entry.label}: version manquante`);
    } else if (!SEMVER_RE.test(entry.version)) {
      errors.push(`- ${entry.label}: version invalide "${entry.version}" (attendu X.Y.Z)`);
    }
  }

  const uniqueVersions = new Set(entries.map((entry) => entry.version).filter(Boolean));
  if (errors.length > 0 || uniqueVersions.size !== 1) {
    console.error("Version sync FAILED:");
    for (const entry of entries) {
      console.error(`  ${entry.label}: ${entry.version ?? "<manquante>"}`);
    }
    for (const err of errors) {
      console.error(err);
    }
    process.exit(1);
  }

  const version = entries[0].version;
  console.log(`Version sync OK: ${version}`);
  return version;
}

function main() {
  const args = process.argv.slice(2);
  if (args.length !== 1) {
    printUsage();
    process.exit(1);
  }

  const arg = args[0];
  if (arg === "--check") {
    checkSync();
    return;
  }

  const currentVersions = TARGETS.map((target) => ({
    label: target.label,
    version: readTargetVersion(target),
  }));

  let nextVersion;
  let oldVersion;
  if (arg === "patch" || arg === "minor" || arg === "major") {
    const valid = currentVersions.every((e) => e.version && SEMVER_RE.test(e.version));
    const unique = new Set(currentVersions.map((e) => e.version));
    if (!valid || unique.size !== 1) {
      console.error("Les versions ne sont pas synchronisées avant incrément :");
      for (const entry of currentVersions) {
        console.error(`  ${entry.label}: ${entry.version ?? "<manquante>"}`);
      }
      process.exit(1);
    }
    oldVersion = currentVersions[0].version;
    nextVersion = bumpSemver(oldVersion, arg);
  } else if (SEMVER_RE.test(arg)) {
    oldVersion = currentVersions[0].version ?? "0.0.0";
    nextVersion = arg;
  } else {
    console.error(`Argument invalide : ${arg}`);
    printUsage();
    process.exit(1);
  }

  for (const target of TARGETS) {
    writeTargetVersion(target, nextVersion);
  }

  console.log(`Version mise à jour : ${oldVersion} -> ${nextVersion}`);
  console.log("Étapes suivantes pour publier la release :");
  console.log(`  1. Mettre à jour CHANGELOG.md avec ## [${nextVersion}]`);
  console.log(`  2. git add Cargo.toml src-tauri/Cargo.toml src-tauri/tauri.conf.json frontend/package.json CHANGELOG.md`);
  console.log(`  3. git commit -m "chore: release v${nextVersion}"`);
  console.log(`  4. git tag v${nextVersion}`);
  console.log(`  5. git push origin main --tags`);
}

main();
