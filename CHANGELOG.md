# Journal des modifications

Toutes les évolutions notables de **Veloway** sont documentées dans ce fichier.
Ce projet suit la gestion de version sémantique ([SemVer](https://semver.org/lang/fr/)).

## [1.0.1] - 2026-12-28

### Correctifs Bluetooth Windows & lecture vidéo
- Correction de la découverte Bluetooth sur Windows (y compris avec dongle USB) : scan ouvert sans filtre multi-services bloquant, adaptateur persistant sur tous les contrôleurs disponibles, pause de stabilisation de 150 ms après `stop_scan`, détection étendue par UUID (`FTMS`, `CPS`, `Tacx FE-C`, `HRS`), nom et identifiant constructeur (`Garmin/Tacx`, `Polar`) avec fallback puissance `Cycling Power`.
- Affichage des périphériques Bluetooth détectés dans la fenêtre **Capteurs Bluetooth** et rappel en cas d'application concurrente ouverte (Incyclist / Zwift).
- Verrouillage strict de la vidéo à `0 km/h` (YouTube HD et MP4) et maintien sur la ligne de départ jusqu'au premier coup de pédale, avec indication **« Pédalez pour démarrer »**.

## [1.0.0] - 2026-12-28

### Installateur Windows & mises à jour automatiques
- Version stable **1.0.0** avec installeur Windows **NSIS** (`currentUser`, sans droits administrateur, français par défaut) et paquet **MSI**.
- Vérification et installation automatiques des mises à jour signées via GitHub Releases (`tauri-plugin-updater` + `tauri-plugin-process`) avec suivi de progression en direct.
- Résolution automatique de `ffmpeg` / `ffmpeg.exe` placé à côté de l'exécutable ou dans le `PATH` système.
- Scripts `scripts/bump-version.mjs` et `scripts/build-updater-json.mjs` ainsi que pipeline de publication GitHub Actions (`.github/workflows/release.yml`).

### Parcours, vidéo & entraînement
- Catalogue intégré de **116 circuits vidéo HD filmés à vélo** (dont 102 en France classés par massif) avec streaming direct, téléchargement local et optimisation automatique **1080p 60 fps**.
- Pilotage Bluetooth **FTMS** (Tacx Flux 2 et home-trainers compatibles) et ceinture cardiaque **HRS** (Polar H10) avec fenêtre de diagnostic et test de résistance `+6 %`.
- Mode **ERG** avec 6 séances structurées calibrées sur la FTP, import de séances Zwift **`.zwo`**, départ au kilomètre libre et reprise automatique.
- Cockpit minimaliste pilotable au clavier, minimap Plan/Satellite, fantômes (record personnel ou lièvre en watts), tableau de bord personnel et export **`.GPX` / `.TCX`**.
