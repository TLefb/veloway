# Veloway

Application open-source, légère et 100 % en français pour rouler sur home trainer connecté (**Tacx Flux 2** et tout home trainer Bluetooth **FTMS**) avec ceinture cardiaque (**Polar H10** / Bluetooth **HRS**).

Conçue pour tourner de façon fluide sur un PC sans carte graphique dédiée (cible de référence : **Dell OptiPlex 3240 AIO**, Intel Core i5-6500 / Intel HD 530 / 16 Go RAM, Windows 10/11) grâce au décodage matériel H.264.

## Points forts

- **100 % vraies vidéos HD filmées à vélo** :
  - **13 parcours vidéo HD H.264 prêts dès le premier lancement** en streaming direct (sans attendre plusieurs Go de téléchargement), dont *Le Petit Menglonnais (Vercors)*, *Landes de Gascogne*, *Laon – Paris*, *Lago del Sambuco (Alpes suisses, +1 083 m)*, *Nienstedter Pass (+669 m)*, *Polygyros (+723 m)*, *Aublain – Harcig (Ardennes)*…
  - **+ 23 parcours vidéo RLV téléchargeables en 1 clic** dans le catalogue (archives Van Gestel dont 19 en France : *Col de Rousset*, *Col de Menée*, *Col de Grimone*, *Col de Pennes*, *Valdrôme*, *Source de la Drôme*…).
- **Dénivelé réaliste et fluide** : ré-échantillonnage uniforme + lissage Savitzky-Golay des traces GPX, physique vélo réelle (vitesse calculée depuis les watts + poids + vraie pente à 100 %), pilotage FTMS (`0x11` *Indoor Bike Simulation*) lissé à 1 Hz dans les bornes du Tacx Flux 2 (`-5 %` à `+16 %`), réglage d'intensité des côtes (50 % / 75 % / 100 %) sans fausser la vitesse ni les chronos.
- **Synchro vidéo en boucle fermée** : régulateur proportionnel qui garde la vidéo calée au mètre près sur la pente sans saut ni gel.
- **Reconnexion Bluetooth silencieuse** : détection et reconnexion automatique du home trainer et de la ceinture cardiaque.
- **Fantômes & lièvres** : historique local intégré, course contre son meilleur chrono précédent ou un lièvre réglable.
- **Automatisation Antigravity** : utilitaire `veloway-cli` et skill Antigravity inclus pour ajouter n'importe quel autre col filmé (YouTube POV 1080p H.264 + GPX) ou dossier RLV.

## Installation sous Windows

1. Télécharger l'installeur Windows (`.exe` NSIS ou `.msi`) ainsi que `veloway-cli.exe` depuis les artefacts de la dernière exécution GitHub Actions (`veloway-windows`).
2. Lancer l'installeur **Veloway** (installation utilisateur, en français).
3. Allumer le **Tacx Flux 2** et mettre la ceinture **Polar H10** : l'application se connecte automatiquement en Bluetooth.
4. Dans **Réglages**, renseigner le poids du cycliste, du vélo et la fréquence cardiaque maximale.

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
veloway-cli from-youtube --url "https://youtu.be/..." --gpx trace.gpx --name "Col du Tourmalet" --region "Pyrénées"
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
