# Journal des modifications

Toutes les évolutions notables de **Veloway** sont documentées dans ce fichier.
Ce projet suit la gestion de version sémantique ([SemVer](https://semver.org/lang/fr/)).

## [1.0.5] - 2026-12-29

### Synchronisation vidéo sans retour arrière, stabilité FTMS & roue libre affinée
- **Fin des retours en arrière vidéo (YouTube & MP4)** : suppression totale des sauts `seekTo` vers l'arrière ; si la vidéo prend un peu d'avance, la vitesse de lecture ralentit doucement au lieu de rembobiner.
- **Vitesse vidéo fidèle à l'allure** : suppression du plancher artificiel `0,75×` sur YouTube (`0,25×` → `2,0×` réactif sur 1,2 s) et abaissement du plancher MP4 à `0,25×` (`0,25×` → `2,2×` continu, mise à jour toutes les 250 ms).
- **Déduplication des commandes FTMS** : envoi de la pente/puissance uniquement sur variation `≥ 0,2 %` ou keepalive `8 s`, divisant par ~8 le trafic GATT sur le dongle Bluetooth USB.
- **Grâce de roue libre en descente ajustée à `4 s`** (contre `10 s`) pour un freinage et une pause plus naturels dès qu'on s'arrête de pédaler.

## [1.0.4] - 2026-12-29

### Correctif connexion WinRT `btleplug` sur Tacx Flux 2 (Windows)
- **Contournement du bug `already_connected=true` / `Not connected` de `btleplug` WinRT** : appelle systématiquement `peripheral.connect()` (sans sauter la connexion quand le flag WinRT est passé à `true` après un premier `Unreachable`), avec jusqu'à 3 tentatives espacées de `500 ms` sans couper le lien radio entre deux essais.
- **Priorité au home-trainer et stabilisation radio USB** : pause de `400 ms` après `stop_scan`, connexion du home-trainer **avant** la ceinture cardiaque avec un espacement de `500 ms` entre les deux capteurs (évite la saturation du dongle Bluetooth USB).

## [1.0.3] - 2026-12-28

### Fiabilité connexion Tacx Flux 2 sous Windows & diagnostic BLE complet
- **Séquence d'abonnement FTMS sécurisée** : abonnement aux données (`2AD2` / `2A63`) et ouverture du flux de notifications avant l'initialisation du point de contrôle (`2AD9`), avec timeouts explicites (`10 s` connexion / découverte, `8 s` abonnement) et nouvelle tentative de découverte GATT après `350 ms` si le cache WinRT renvoie 0 service.
- **Rafraîchissement automatique de l'adaptateur BLE** après 2 échecs consécutifs de connexion trainer (évite les handles WinRT périmés).
- **Diagnostic BLE complet dans l'interface et Homy** : les erreurs de connexion trainer restent affichées dans **Capteurs Bluetooth** même quand la ceinture FC est connectée, et chaque étape (`BLE SCAN`, `BLE CONNECTING`, `BLE SERVICES`, `BLE SUBSCRIBE ERROR`, `BLE CONNECT ERROR`) est journalisée dans le flux de debug.

## [1.0.2] - 2026-12-28

### Stabilité home-trainer, physique en descente & diagnostic Homy
- **Descente & pause automatique sans à-coups** : roue libre naturelle pendant 10 s en descente (`≤ -1 %`) avant freinage virtuel progressif jusqu'à `0 km/h` ; sur plat et côte, décélération douce jusqu'à `0 km/h` avant la mise en pause automatique (fin du saut brutal vitesse → `0`). `CdA` ajusté à `0.41` pour des vitesses plus réalistes.
- **Reconnexion Bluetooth fiable après pause prolongée** : détection de fermeture du flux GATT Windows WinRT + watchdog silence (`20 s` trainer, `30 s` ceinture) qui libère proprement les connexions endormies pour reprendre au premier coup de pédale.
- **Durcissement BLE & FTMS** : expiration indépendante de la puissance et de la cadence (`1,5 s`), filtre anti-pic Tacx Flux à `0 rpm`, backoff du scan BLE (`4 s → 15 s → 30 s`) quand le home-trainer est déjà connecté, et re-demande automatique de `Request Control` sur réponse FTMS `Control Not Permitted` (`0x05`).
- **Anti-veille écran Windows** : maintien de l'écran allumé pendant toute sortie active (`keepawake`).
- **Recadrage YouTube HD** : recadrage propre (`scale(1.18)`) masquant le bandeau de titre coupé en haut pendant les pauses.
- **Diagnostic BLE & flux optionnel vers Homy** : journal local `%LOCALAPPDATA%\Veloway\debug-telemetry.log` + bouton **« Copier le log de diagnostic »** dans **Capteurs Bluetooth**, et option désactivée par défaut dans **Réglages** pour envoyer le flux de debug toutes les 3 s vers Homy (`https://veloway.homylab.dev/v1/telemetry`).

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
