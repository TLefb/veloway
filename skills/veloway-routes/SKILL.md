---
name: veloway-routes
description: Télécharger, assembler ou importer des parcours vélo en vraie vidéo HD (RLV streaming, archives locales ou vidéo YouTube POV synchronisée sur GPX) directement dans l'application Veloway. Utiliser dès que l'utilisateur demande un nouveau circuit, col, sortie vélo ou entraînement pour Veloway.
---

# Veloway Routes — Parcours vélo en vraie vidéo HD

Ce skill permet d'ajouter facilement des parcours **100 % vidéo HD réelle** synchronisée au dénivelé dans **Veloway** à l'aide de `veloway-cli`. Ne jamais proposer de diaporamas photo : chaque parcours doit être une vraie route filmée en vidéo fluide.

## Où sont stockés les parcours

Par défaut, Veloway surveille le dossier de données utilisateur :
- **Windows** : `%LOCALAPPDATA%\Veloway\routes\`
- **Linux** : `~/.local/share/veloway/routes/`

Dès qu'un nouveau dossier contenant `route.json` y est ajouté, Veloway l'affiche automatiquement sur l'écran d'accueil sans redémarrage.

## Stratégie de sourcing (dans l'ordre de priorité)

Quand l'utilisateur demande un parcours (ex. *« Ajoute le col du Tourmalet dans Veloway »*, *« Je veux monter l'Alpe d'Huez »*, *« Trouve-moi un beau col alpin en vidéo »*) :

### 1. Vérifier d'abord le catalogue RLV & Vidéo HD gratuit (102 entrées France, 115+ au total)
Lancer :
```bash
veloway-cli catalog list
```
Le catalogue rassemble une large bibliothèque française et européenne de **vrais parcours vidéo filmés** :
- **7 flux H.264 directs en France** (+ routes européennes en streaming HD instantané, sans téléchargement lourd),
- **76 cols et régions mythiques de France en Vidéo HD YouTube** (Alpes, Pyrénées, Provence & Verdon, Vercors & Drôme, Alsace & Jura, Corse & Côte d'Azur… — installation instantanée en ~2 s, zéro Go téléchargé, lecture synchronisée via le lecteur officiel YouTube IFrame HD),
- **19 archives locales Van Gestel RLV (Vercors / Drôme)** (plus archives européennes, avec transcodage automatique H.264 disponible pour un décodage matériel fluide).

Si un parcours correspond à la demande :
```bash
veloway-cli catalog download <catalog-id>
```
Les vrais fichiers RLV et flux synchronisés offrent une correspondance vidéo ↔ pente fidèle au terrain.

### 2. Pour n'importe quel col ou route absent du catalogue (YouTube POV + trace GPX)
Idéal pour des cols précis comme l'*Alpe d'Huez*, le *Mont Ventoux*, le *Col du Tourmalet* ou le *Col du Galibier* :
1. Trouver une **vraie vidéo cyclisme POV stabilisée** sur YouTube (caméra guidon/avant, montée continue sans coupures, **1080p H.264** privilégié pour un décodage matériel fluide).
2. Trouver ou préparer la **trace `.gpx` réelle correspondante** (même départ et même arrivée que la vidéo, avec altitudes réelles).
3. Assembler le parcours vidéo HD synchronisé sur le dénivelé réel lissé :
```bash
veloway-cli from-youtube \
  --url "<youtube-url>" \
  --gpx "<chemin-vers-trace.gpx>" \
  --name "Col du Tourmalet" \
  --region "Hautes-Pyrénées" \
  --country "FR"
```
`veloway-cli` télécharge la vidéo en 1080p H.264 (via `yt-dlp` / `ffmpeg`), ré-échantillonne le GPX tous les 20 m, lisse les pentes (Savitzky-Golay), calcule la courbe temps ↔ distance pondérée par la pente, génère la vignette et enregistre le tout dans le dossier Veloway.

### 3. Importer un dossier RLV local déjà téléchargé
Pour un dossier Incyclist / ErgoPlanet / Tacx / Van Gestel contenant un `.mp4` et sa trace (`.gpx`, `.epm` ou `.rlv`) :
```bash
veloway-cli import-rlv \
  --dir "<dossier-contenant-mp4-et-gpx-ou-epm>" \
  --name "Alpe d'Huez" \
  --region "Isère" \
  --country "FR" \
  --transcode-h264
```
L'option `--transcode-h264` garantit une lecture fluide par décodage matériel si la source est en AV1 ou HEVC.

## Séances structurées `.zwo` (mode ERG)

Antigravity peut aussi créer des séances structurées sur mesure au format standard Zwift `.zwo` et les déposer directement dans le dossier des séances Veloway :
- **Windows** : `%LOCALAPPDATA%\Veloway\workouts\`
- **Linux** : `~/.local/share/veloway/workouts/`

L'utilisateur peut également importer n'importe quel fichier `.zwo` directement depuis l'interface via **Ajouter des parcours → Séances (.zwo)**. Chaque séance importée apparaît immédiatement dans **Mode de sortie → Séance guidée (ERG)**.

Exemple minimal de fichier `.zwo` valide :
```xml
<workout_file>
  <name>Endurance Vallonnée 45 min</name>
  <description>Échauffement progressif suivi de 4 répétitions au tempo et récupération.</description>
  <sportType>bike</sportType>
  <workout>
    <Warmup Duration="600" PowerLow="0.50" PowerHigh="0.65" />
    <IntervalsT Repeat="4" OnDuration="240" OffDuration="180" OnPower="0.85" OffPower="0.58" Cadence="85" />
    <SteadyState Duration="300" Power="0.72" />
    <Cooldown Duration="300" PowerLow="0.60" PowerHigh="0.45" />
  </workout>
</workout_file>
```

## Vérification qualité avant de confirmer à l'utilisateur

Toujours vérifier avec `veloway-cli list` que le parcours apparaît bien avec :
- Une distance cohérente (km)
- Un D+ réaliste (sans pics GPS aberrants)
- Une pente max crédible (≤ 22 %)
- Le mode `video` actif (flux streaming HD ou fichier MP4 H.264 présent)

Puis annoncer simplement en français à l'utilisateur : nom du parcours, distance, D+, pente max — prêt à rouler en Vidéo HD dans Veloway.
