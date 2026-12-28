# Veloway

Application open-source, légère et 100 % en français pour rouler sur home trainer connecté (**Tacx Flux 2** et tout home trainer Bluetooth **FTMS**) avec ceinture cardiaque (**Polar H10** / Bluetooth **HRS**).

Conçue pour tourner de façon fluide à 60 ips sans carte graphique dédiée (cible de référence : **Dell OptiPlex 3240 AIO**, Intel Core i5-6500 / Intel HD 530 / 16 Go RAM, Windows 10/11).

## Points forts

- **Double mode visuel** :
  - **Vidéo réelle (RLV)** : fichiers locaux MP4 (H.264 recommandé pour le décodage matériel Quick Sync) synchronisés au mètre près avec le dénivelé.
  - **Vue rue** : diaporama fluidifié à partir de n'importe quel fichier `.gpx`, propulsé par **Panoramax (IGN / OpenStreetMap France)** gratuitement et sans clé API, ou **Google Street View** en option avec clé personnelle.
- **Dénivelé réaliste et fluide** : ré-échantillonnage uniforme (20 m) + lissage Savitzky-Golay des traces GPX, physique vélo complète (vitesse virtuelle calculée à partir des watts, du poids et de la vraie pente à 100 %), pilotage FTMS (`0x11` *Indoor Bike Simulation*) lissé à 1 Hz dans les limites du Flux 2 (`-5 %` à `+16 %`), réglage optionnel d'intensité des côtes (50 % / 75 % / 100 %) sans fausser la vitesse ni les chronos.
- **Reconnexion Bluetooth silencieuse** : détection et reconnexion automatique du home trainer et du capteur cardiaque au lancement.
- **Fantômes & lièvres** : historique local intégré, course contre son meilleur chrono précédent sur chaque parcours ou contre un lièvre à puissance constante.
- **Automatisation Antigravity** : catalogue gratuit en 1 clic dans l'application, utilitaire `veloway-cli`, et skill Antigravity prêt à l'emploi pour ajouter des circuits en demandant simplement en français.

## Installation sous Windows

1. Télécharger l'installeur Windows (`.exe` NSIS ou `.msi`) ainsi que `veloway-cli.exe` depuis les artefacts de la dernière exécution GitHub Actions (`veloway-windows`).
2. Lancer l'installeur **Veloway** (installation utilisateur, en français).
3. Allumer le **Tacx Flux 2** et mettre la ceinture **Polar H10** : l'application se connecte automatiquement en Bluetooth.
4. Dans **Réglages**, renseigner le poids du cycliste, du vélo et la fréquence cardiaque maximale.

## Automatiser l'ajout de parcours avec Antigravity

Copier le dossier `skills/veloway-routes/` dans les skills Antigravity du PC (par exemple `%USERPROFILE%\.gemini\config\skills\veloway-routes\`) et placer `veloway-cli.exe` dans le `PATH`.

Il suffit ensuite de demander à Antigravity en français :
- *« Ajoute le col du Galibier dans Veloway »*
- *« Crée une boucle de 25 km autour de chez moi en Vue rue »*
- *« Télécharge un parcours vallonné gratuit depuis le catalogue »*

Veloway surveille le dossier `%LOCALAPPDATA%\Veloway\routes\` en direct : les nouveaux parcours apparaissent immédiatement sur l'écran d'accueil.

## Commandes `veloway-cli`

```bash
veloway-cli list
veloway-cli catalog list
veloway-cli catalog download <id>
veloway-cli import-gpx --gpx trace.gpx --name "Col du Galibier" --region "Alpes" --panoramax
veloway-cli import-rlv --dir ./mon-dossier-rlv --name "Col de Carabès" --transcode-h264
veloway-cli from-youtube --url "https://youtu.be/..." --gpx trace.gpx --name "Mont Ventoux"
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

## Architecture

- `crates/veloway-core` — moteur pur Rust (physique, lissage altimétrique, codecs BLE FTMS/HRS, `btleplug`, simulateur, RLV/GPX/Panoramax, catalogue, historique et fantômes).
- `crates/veloway-cli` — CLI d'import/création de parcours + serveur local HTTP/WebSocket pour le mode web et les tests E2E.
- `src-tauri` — enveloppe desktop Tauri 2 (WebView2, BLE natif, serveur média Range local, surveillance de dossier).
- `frontend` — interface React/TypeScript/Vite (typographie Barlow, mode cinéma plein écran).
- `skills/veloway-routes` — skill Antigravity pour la création automatisée de circuits.

## Licence

MIT
