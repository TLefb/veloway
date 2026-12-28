---
name: veloway-routes
description: Créer, télécharger ou importer des parcours vélo (vraies vidéos RLV ou Vue rue Panoramax / Google Street View sur GPX) directement dans l'application Veloway. Utiliser dès que l'utilisateur demande un nouveau circuit, col, sortie vélo ou entraînement pour Veloway.
---

# Veloway Routes — Création automatisée de parcours

Ce skill permet d'ajouter facilement des parcours dans **Veloway** (en vraie vidéo synchronisée au dénivelé ou en Vue rue Panoramax / Google Street View) à l'aide de `veloway-cli`.

## Où sont stockés les parcours

Par défaut, Veloway surveille le dossier de données utilisateur :
- **Windows** : `%LOCALAPPDATA%\Veloway\routes\`
- **Linux** : `~/.local/share/veloway/routes/`

Dès qu'un nouveau dossier contenant `route.json` y est ajouté, Veloway l'affiche automatiquement sur l'écran d'accueil sans redémarrage.

## Stratégie de sourcing (dans l'ordre de priorité)

Quand l'utilisateur demande un parcours (ex. *« Ajoute le col du Tourmalet »*, *« Fais-moi une sortie vallonnée de 25 km en Provence »*, *« Une boucle de 20 km autour d'Annecy »*) :

### 1. Vérifier d'abord le catalogue RLV gratuit (vraie vidéo calibrée)
Lancer :
```bash
veloway-cli catalog list
```
Si un parcours correspond à la demande (ou un col proche de qualité) :
```bash
veloway-cli catalog download <catalog-id>
```
Les vrais fichiers RLV offrent la meilleure synchro vidéo ↔ pente au mètre près.

### 2. Si l'utilisateur veut un lieu précis avec une vraie vidéo POV (YouTube + GPX)
1. Trouver la trace `.gpx` exacte du parcours (Komoot, RideWithGPS, OpenRouteService, ou générer l'itinéraire routier vélo via OSRM + enrichissement altimétrique IGN / Open-Elevation).
2. Trouver une vidéo cyclisme POV stable (caméra guidon / avant, sans coupures) du même parcours sur YouTube (privilégier le format H.264 1080p pour un décodage matériel optimal sur Intel HD 530).
3. Assembler le parcours avec synchro automatique pondérée par la pente :
```bash
veloway-cli from-youtube \
  --url "<youtube-url>" \
  --gpx "<chemin-vers-trace.gpx>" \
  --name "Col du Galibier" \
  --region "Alpes" \
  --country "FR"
```
`veloway-cli` télécharge la vidéo en H.264 (via `yt-dlp` / `ffmpeg`), ré-échantillonne le GPX tous les 20 m, lisse les pentes (Savitzky-Golay), calcule la courbe temps ↔ distance pondérée par la pente, génère la vignette et enregistre le tout dans le dossier Veloway.

### 3. Pour n'importe quel lieu ou boucle personnalisée (Vue rue Panoramax / Street View)
C'est l'option la plus rapide et universelle (ex. *« Une boucle de 20 km autour de chez moi »* ou n'importe quel col sans vidéo POV) :
1. Obtenir ou construire le `.gpx` de la route (itinéraire vélo réel sur route carrossable, avec altitudes réelles).
2. Importer le parcours avec résolution automatique des panoramas **Panoramax** (gratuit, sans clé API, couverture IGN/OSM France) :
```bash
veloway-cli import-gpx \
  --gpx "<chemin-vers-trace.gpx>" \
  --name "Boucle du Lac d'Annecy" \
  --region "Haute-Savoie" \
  --country "FR" \
  --panoramax
```

### 4. Importer un dossier RLV déjà téléchargé (Incyclist / ErgoPlanet / Tacx)
```bash
veloway-cli import-rlv \
  --dir "<dossier-contenant-mp4-et-gpx-ou-epm>" \
  --name "Nom du parcours" \
  --region "Région"
```

## Vérification qualité avant de confirmer à l'utilisateur

Toujours vérifier avec `veloway-cli list` que le parcours apparaît bien avec :
- Une distance cohérente (km)
- Un D+ réaliste (sans pics GPS aberrants)
- Une pente max crédible (≤ 22 %)
- Un mode visuel actif (`video` avec fichier MP4 présent, ou `streetview` avec panoramas résolus)

Puis annoncer simplement en français à l'utilisateur : nom du parcours, distance, D+, pente max et mode visuel — prêt à rouler dans Veloway.
