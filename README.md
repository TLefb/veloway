# Veloway

Application open-source, légère et 100 % en français pour rouler en intérieur sur home-trainer connecté (**Tacx Flux 2** et tout home-trainer Bluetooth **FTMS**) avec ceinture cardiaque (**Polar H10** / Bluetooth **HRS**).

Conçue pour rester fluide sur un PC sans carte graphique dédiée (cible de référence : **Dell OptiPlex 3240 AIO**, Intel Core i5-6500 / Intel HD 530 / 16 Go RAM, Windows 10/11) grâce au décodage matériel H.264 et une interface sobre, lisible et sans abonnement.

## Points forts

- **116 circuits vidéo HD filmés à vélo (dont 102 en France par massif)** :
  - Parcours français organisés par massif (**Alpes**, **Pyrénées**, **Provence & Verdon**, **Vercors & Drôme**, **Alsace & Jura**, **Corse & Côte d'Azur**, **Autres**) ainsi que des grands cols européens.
  - Streaming direct HD H.264 dès le lancement et téléchargement local RLV en 1 clic, avec recherche instantanée, filtres par difficulté/territoire, favoris et sélection *Au hasard*.
- **Bluetooth BLE Tacx Flux 2 + Polar H10 avec diagnostic & test résistance** :
  - Connexion et reconnexion automatiques du home-trainer (**FTMS**) et de la ceinture cardiaque (**HRS**).
  - Fenêtre **Capteurs Bluetooth** en direct accessible depuis la barre supérieure : puissance instantanée (W), cadence (rpm), fréquence cardiaque (bpm), zone cardiaque estimée, dernière commande FTMS envoyée, bascule du mode simulateur et **test de résistance en 1 clic (`+6 % · 3 s`)**.
- **Dénivelé réaliste, synchro vidéo & télémétrie d'ascension** :
  - Ré-échantillonnage uniforme + lissage Savitzky-Golay des traces GPX, physique vélo réelle (watts, poids cycliste/vélo, pente à 100 %), pilotage FTMS (`0x11` *Indoor Bike Simulation*) lissé à 1 Hz (`-5 %` à `+16 %`) et réglage d'intensité des côtes (25 % à 100 %) sans fausser la vitesse ni les chronos.
  - Synchronisation vidéo en boucle fermée, aperçu de pente à 300 m, **VAM en direct (`m/h`)**, **dénivelé restant (`Reste +XXX m`)**, pause automatique et raccourcis clavier cockpit (`Espace`, `↑`/`↓`, `Z` zoom 3 km, `F` plein écran, `Échap`).
- **Mode ERG, 6 séances intégrées & import Zwift `.zwo`** :
  - 6 séances structurées calibrées sur votre **FTP** (récupération, endurance, tempo, seuil, VO2max…) + import de séances **`.zwo`** par glisser-déposer.
  - Pilotage FTMS *Target Power* en direct avec ajustement `-5 % / +5 %`, passage au bloc suivant et alertes sonores de changement de bloc.
- **Départ au kilomètre libre & reprise automatique** :
  - Choisissez librement le kilomètre de départ sur le profil altimétrique (parfait pour attaquer directement le pied d'un col) ou reprenez automatiquement une sortie interrompue à l'endroit exact où vous l'avez laissée.
- **Minimap interactive (Plan & Satellite) et fantômes** :
  - Minimap style Maps basculable **Plan / Satellite** avec trace GPX complète, cap en direct et position du fantôme (meilleur chrono personnel ou lièvre en watts).
- **Tableau de bord personnel, objectifs & export `.GPX` / `.TCX`** :
  - Cumul total (sorties, distance, D+, temps, kJ), **objectif hebdomadaire en km** configurable, série de semaines actives, **grille d'activité sur 28 jours**, VAM moyenne sur le résumé, suppression sécurisée d'une sortie de l'historique et **export `.GPX` / `.TCX`** en 1 clic (Strava, Garmin Connect, Intervals.icu).
- **Installateur Windows, mises à jour automatiques & automatisation Antigravity** :
  - Installeur Windows complet (`.exe` NSIS en mode `currentUser` sans droits administrateur et `.msi`), mises à jour automatiques signées via GitHub Releases, utilitaire `veloway-cli` et **skill Antigravity** (`skills/veloway-routes/`) pour ajouter n'importe quel nouveau col filmé en une phrase.

## Installation sous Windows

1. Ouvrir la page de téléchargement **[https://tlefb.github.io/veloway/](https://tlefb.github.io/veloway/)** (ou directement [GitHub Releases](https://github.com/TLefb/veloway/releases/latest)) et télécharger l'installeur **`Veloway_<version>_x64-setup.exe`** (NSIS recommandé, ou **`.msi`**).
2. Lancer l'installeur **Veloway** : l'installation s'effectue en mode **utilisateur courant (`currentUser`)**, **sans droits administrateur**, en français par défaut (dossier Démarrer `Veloway`, WebView2 téléchargé automatiquement si absent).
3. *(Optionnel — recommandé pour l'optimisation automatique 1080p 60 fps des vidéos locales)* Installer FFmpeg en une commande dans PowerShell (ou placer `ffmpeg.exe` à côté de `Veloway.exe`) :
   ```powershell
   winget install Gyan.FFmpeg
   ```
4. Pédaler 2 tours de pédalier pour réveiller le **Tacx Flux 2** et humidifier les électrodes du **Polar H10** : l'application se connecte automatiquement en Bluetooth (vérifiable à tout moment dans la fenêtre **Capteurs Bluetooth** avec le bouton de test `+6 %`).
5. Dans **Réglages**, renseigner le poids du cycliste, du vélo, la fréquence cardiaque maximale, la FTP et l'objectif hebdomadaire en km.

### Mises à jour automatiques

L'application vérifie automatiquement la disponibilité de nouvelles versions publiées sur **GitHub Releases** (`latest.json`, vérifiées par signature cryptographique Minisign). Lorsqu'une mise à jour est disponible, elle peut être téléchargée et installée directement depuis l'application puis redémarrée automatiquement.

## Publier une nouvelle version

1. Mettre à jour la version de manière synchronisée dans les 4 manifestes (`Cargo.toml`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `frontend/package.json`) :
   ```bash
   node scripts/bump-version.mjs patch
   ```
   *(remplacer `patch` par `minor`, `major` ou une version explicite `X.Y.Z` ; `--check` vérifie la synchronisation).*
2. Ajouter la section correspondante dans `CHANGELOG.md` (`## [X.Y.Z] - YYYY-MM-DD`).
3. Valider, taguer et pousser pour déclencher la release Windows signée :
   ```bash
   git add Cargo.toml src-tauri/Cargo.toml src-tauri/tauri.conf.json frontend/package.json CHANGELOG.md
   git commit -m "chore: release vX.Y.Z"
   git tag vX.Y.Z
   git push --tags
   ```

## Ajouter des cols supplémentaires avec Antigravity

Copier le dossier `skills/veloway-routes/` dans les skills Antigravity du PC (`%USERPROFILE%\.gemini\config\skills\veloway-routes\`) et placer `veloway-cli.exe` dans le `PATH`.

Il suffit ensuite de demander à Antigravity en français :
- *« Télécharge le Col de Rousset dans Veloway »*
- *« Ajoute le col du Tourmalet en vidéo HD dans Veloway »*

Veloway surveille `%LOCALAPPDATA%\Veloway\routes\` en direct : chaque nouveau parcours apparaît immédiatement sur l'écran d'accueil.

## Commandes `veloway-cli`

```bash
veloway-cli list
veloway-cli catalog list
veloway-cli catalog download <id>
veloway-cli from-youtube --url "https://youtu.be/..." --gpx trace.gpx --name "Col du Tourmalet" --region "Hautes-Pyrénées" --country "FR"
veloway-cli import-rlv --dir ./mon-dossier-rlv --name "Col de Rousset" --transcode-h264
veloway-cli serve --simulator --static-dir frontend/dist
```

## Développement & tests

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

cd frontend && pnpm install && pnpm exec tsc --noEmit && pnpm build
cd ../tests/e2e && pnpm install && pnpm test
```

## Licence

MIT
