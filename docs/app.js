const REPO = "TLefb/veloway";
const LATEST_RELEASE_API = `https://api.github.com/repos/${REPO}/releases/latest`;

function formatMegabytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return null;
  }
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(1).replace(".", ",")} Mo`;
}

function formatDateFr(isoDate) {
  if (!isoDate) {
    return null;
  }
  const parsed = new Date(isoDate);
  if (Number.isNaN(parsed.getTime())) {
    return null;
  }
  return new Intl.DateTimeFormat("fr-FR", {
    day: "numeric",
    month: "long",
    year: "numeric",
  }).format(parsed);
}

async function hydrateLatestRelease() {
  const exeBtn = document.getElementById("download-exe-btn");
  const ctaLabel = document.getElementById("download-cta-label");
  const ctaMeta = document.getElementById("download-cta-meta");
  const msiLink = document.getElementById("download-msi-link");
  const notesLink = document.getElementById("release-notes-link");
  const dateMeta = document.getElementById("release-date-meta");
  const filenameEl = document.getElementById("installer-filename");

  if (!exeBtn || !ctaLabel || !ctaMeta) {
    return;
  }

  try {
    const response = await fetch(LATEST_RELEASE_API, {
      headers: { Accept: "application/vnd.github+json" },
    });
    if (!response.ok) {
      return;
    }

    const release = await response.json();
    const assets = Array.isArray(release.assets) ? release.assets : [];
    const exeAsset = assets.find(
      (asset) =>
        typeof asset.name === "string" &&
        asset.name.toLowerCase().endsWith("-setup.exe")
    );
    const msiAsset = assets.find(
      (asset) =>
        typeof asset.name === "string" &&
        asset.name.toLowerCase().endsWith(".msi")
    );

    const rawTag =
      typeof release.tag_name === "string" ? release.tag_name.trim() : "";
    const version = rawTag.replace(/^v/i, "");

    if (exeAsset && typeof exeAsset.browser_download_url === "string") {
      exeBtn.href = exeAsset.browser_download_url;
      if (filenameEl) {
        filenameEl.textContent = exeAsset.name;
      }
    }

    if (msiAsset && msiLink && typeof msiAsset.browser_download_url === "string") {
      msiLink.href = msiAsset.browser_download_url;
      const msiSize = formatMegabytes(msiAsset.size);
      msiLink.textContent = msiSize ? `Paquet MSI (${msiSize})` : "Paquet MSI";
    }

    if (notesLink && typeof release.html_url === "string") {
      notesLink.href = release.html_url;
    }

    if (version) {
      ctaLabel.textContent = `Télécharger Veloway v${version}`;
      const exeSize = exeAsset ? formatMegabytes(exeAsset.size) : null;
      ctaMeta.textContent = exeSize
        ? `Windows 10/11 (64 bits) — ${exeSize}`
        : "Windows 10/11 (64 bits)";
    }

    const publishedFr = formatDateFr(release.published_at);
    if (dateMeta && publishedFr) {
      dateMeta.textContent = `Publiée le ${publishedFr} — sans droits administrateur`;
    }
  } catch {
  }
}

function setupCopyButton() {
  const button = document.getElementById("copy-ffmpeg-btn");
  const codeEl = document.getElementById("ffmpeg-cmd");
  if (!button || !codeEl) {
    return;
  }

  let resetTimer = null;
  button.addEventListener("click", async () => {
    const command = codeEl.textContent?.trim() ?? "";
    if (!command) {
      return;
    }
    try {
      await navigator.clipboard.writeText(command);
      button.textContent = "Copié";
      button.classList.add("copy-btn--copied");
      if (resetTimer !== null) {
        window.clearTimeout(resetTimer);
      }
      resetTimer = window.setTimeout(() => {
        button.textContent = "Copier";
        button.classList.remove("copy-btn--copied");
      }, 2000);
    } catch {
      button.textContent = "Sélectionnez le texte";
    }
  });
}

setupCopyButton();
void hydrateLatestRelease();
