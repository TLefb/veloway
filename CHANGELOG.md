# Journal des modifications

Toutes les évolutions notables de **Veloway** sont documentées dans ce fichier.
Ce projet suit la gestion de version sémantique ([SemVer](https://semver.org/lang/fr/)).

## [1.3.0] - 2026-12-29

### Préparation automatique de toutes les vidéos présentes au lancement
- **Pré-préparation automatique au démarrage (`VideoPreloader`)** : dès le lancement de Veloway (après l'initialisation des parcours), toutes les vidéos présentes dans la bibliothèque qui ne sont pas encore finalisées en local (`video_60fps.mp4`) sont automatiquement téléchargées et préparées en arrière-plan, séquentiellement (1 parcours à la fois : favoris → France → parcours les plus courts en premier).
- **Priorité absolue aux sorties et à l'utilisateur** : la préparation se met automatiquement en pause dès qu'une sortie démarre (puis reprend à la fin), cède immédiatement la bande passante si vous lancez un autre parcours ou installez depuis le catalogue, et se rattache sans redémarrer si vous lancez le parcours déjà en cours de préparation.
- **Robuste sur le terrain** : backoff exponentiel (`1 min → 5 min → 30 min`) sur coupure réseau transitoire, pause automatique si le disque est plein (reprise dès suppression d'un parcours), plafonnement de la mise à jour auto `yt-dlp` à 1× par session, filtrage des fichiers `.tmp`/`.mp4` dans le watcher pour zéro rafraîchissement parasite, et arrêt propre à la fermeture.
- **Suivi discret sur l'accueil** : bandeau compact `Préparation locale : X / N parcours prêts` et pastille en direct sur la carte en cours, qui disparaissent dès que toute la bibliothèque est prête hors-ligne.

## [1.2.1] - 2026-12-29

### Préparation vidéo locale ultra-rapide (remux instantané & encodage GPU)
- **Remux rapide en quelques secondes (fini les 2+ heures de traitement)** : toutes les vidéos déjà en H.264 8-bit (`yuv420p` / `yuvj420p`) ≤ 1920×1080 (30 ou 60 fps) — soit la quasi-totalité des circuits YouTube, Incyclist, Meisterlampe et Van Gestel — passent désormais par un simple remux `-c:v copy -movflags +faststart` sans ré-encodage ni perte de qualité (~5 s au lieu de 2+ heures sur Intel i5-6500).
- **Encodage matériel GPU pour les rares vidéos AV1 / VP9 / HEVC / 4K** : détection automatique de l'encodeur matériel Windows (`h264_qsv` Intel Quick Sync, `h264_nvenc`, `h264_amf`, `h264_mf -hw_encoding 1`) avec suppression des filtres CPU lents (`unsharp`, doublage logiciel `framerate=60`), watchdog anti-gel de `60 s`, filtre sûr à dimensions paires sans upscale (`scale=-2:'trunc(min(ih,1080)/2)*2':flags=bilinear`), GOP `-g 120`, et fallback automatique vers `libx264 -preset superfast` si l'encodeur GPU échoue ou se fige.
- **Repli remux → transcodage & progression fluide** : en cas d'échec de remux sur un conteneur atypique, repli automatique vers la conversion H.264 ; pourcentage exact de conversion affiché en direct.
- **Libellés alignés** : badges `Local HD` et `Vidéo locale prête · HD`.

## [1.2.0] - 2026-12-29

### 100 % vidéo locale automatique — zéro streaming, zéro bouton manuel
- **Suppression totale du streaming** : suppression complète du lecteur YouTube IFrame et des proxys HTTP de streaming (`/media/remote-stream`, `/media/zip-stream`), avec garde stricte côté moteur (`start_ride` refuse toute sortie vidéo sans fichier MP4 local sur disque) et vérification défensive dans `VideoStage`.
- **Préparation locale 1080p · 60 fps 100 % automatique** : suppression du bouton manuel **« Télécharger en local »**. Au premier clic sur **« Démarrer la sortie »** (ou dès l'installation depuis le catalogue), Veloway télécharge et prépare automatiquement la vidéo en local (`video_60fps.mp4`) avec barre de progression, puis démarre la sortie dès qu'elle est prête. Les départs suivants sont instantanés et hors-ligne.
- **Annulation fiable et reprise immédiate** : bouton explicite **« Annuler le téléchargement »** pendant la préparation (touche `Échap` protégée contre la perte accidentelle d'un téléchargement), arrêt propre de l'arbre de processus (`taskkill /F /T` sous Windows, groupe de processus sous Unix), sérialisation par parcours, rollback sûr ne supprimant jamais un parcours déjà fonctionnel, et fallback automatique vers `video.mp4` local si le transcodage `ffmpeg` échoue.
- **Catalogue simplifié 100 % local** : suppression des filtres et libellés « Streaming HD » / « YouTube », remplacés par les filtres cyclisme (`Tous`, `France`, `Montagne`, `Vallonné`, `Plat`) et badges `1080p · Local`, avec téléchargement sans timeout global de 10 min sur les grosses archives Van Gestel.

## [1.1.0] - 2026-12-29

### Vidéo 100 % locale 1080p · 60 fps pour tous les circuits & grand durcissement qualité
- **Téléchargement 100 % local pour tous les circuits vidéo (YouTube inclus)** : bouton **« Télécharger en local »** disponible sur chaque circuit vidéo, avec installation automatique silencieuse de `yt-dlp` et `ffmpeg`/`ffprobe` dans `%LOCALAPPDATA%\Veloway\tools\` (zéro console Windows, support chemins accentués UTF-8, nettoyage automatique de l'ancien `video.mp4` après optimisation, `kill_on_drop`).
- **Remux rapide intelligent 1080p · 60 fps** : sonde `ffprobe` automatique — si la vidéo est déjà en H.264 1080p 50–60 fps, simple remux `-c:v copy -movflags +faststart` en quelques secondes sans perte de qualité (décodage matériel Intel HD 530 < 5 % CPU), sinon transcodage 1080p 60 fps. Badges **« Local 60 fps »** sur l'accueil.
- **Physique, pentes & vitesse vidéo** : suppression du blocage à `0 km/h` en forte pente à basse puissance (`MIN_PROPULSION_SPEED_MPS = 0.25`), lissage/désécrêtage complet des pentes Meisterlampe/GPX/YouTube (fin des pics `-25 %` à `0 m` et migration automatique des circuits déjà installés), vitesse filmée robuste aux arrêts du filmeur (médiane par segment), `D+ restant` cohérent avec l'hystérésis `1,5 m`, et téléchargement ZIP en streaming disque sans pic RAM.
- **Stabilité Bluetooth / FTMS** : correction de `set_use_simulator` qui effaçait l'état des capteurs à chaque sauvegarde de réglages, reset `0 %` garanti après le test de résistance, replay automatique de la pente/ERG après reconnexion du home-trainer, coupure des scans HR pendant la sortie, fallback `2A63` (CPS) si `2AD2` se fige, priorité FTMS > CPS > nom > Garmin (`0x0087`), verrou fichier log Windows, et sauvegarde/déconnexion BLE propre à la fermeture de l'application.
- **Pause, records & exports** : remise à zéro de `slope_limiter`, `speed_mps` et `power_3s_w` en pause (fin du coup de frein brutal à la reprise et de la puissance fantôme), persistance atomique avant vidage à la fin de sortie, records/fantômes réservés aux sorties complètes (avec départ fantôme aligné sur le checkpoint), reprise réelle au checkpoint (`resumeDistanceM`), récupération automatique d'un `profile.json` corrompu, et distances TCX corrigées sur reprise.
- **Lecteur vidéo & ergonomie sans souris** : fin de la boucle `0:00 → fin` quand la vidéo se termine avant le GPS, calage initial exact avant `play()`, reprise sur erreur YouTube hors-ligne, déverrouillage après échec de téléchargement et réinstallation après suppression, bandeau **« Home-trainer déconnecté »** en sortie, vrais messages d'erreur Tauri affichés, focus clavier `Entrée` dans tous les modals, plein écran Tauri natif (`F`), masquage du curseur en roulant, et validation stricte de l'URL Homy.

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
