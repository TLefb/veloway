# Veloway

Application open-source, légère et 100 % en français pour rouler sur home trainer connecté (**Tacx Flux 2** et tout home trainer Bluetooth **FTMS**) avec capteur cardiaque (**Polar H10** / Bluetooth **HRS**).

Conçue pour tourner de façon fluide à 60 ips même sur un PC de bureau sans carte graphique dédiée (ex. Dell OptiPlex 3240 AIO, Intel Core i5-6500 / HD 530).

## Points forts

- **Double mode visuel** : vraies vidéos de parcours (RLV : MP4 + GPX/EPM/XML) synchronisées au mètre près, **et** mode **Vue rue** (Panoramax IGN/OSM gratuit sans clé API, ou Google Street View en option) sur n'importe quel GPX.
- **Dénivelé réaliste et fluide** : nettoyage/lissage Savitzky-Golay des traces GPX, physique vélo réelle (vitesse calculée depuis les watts + pente + poids + aéro), envoi de pente FTMS (`0x11`) lissé à 1 Hz, réglage optionnel d'intensité des côtes sans fausser les chronos.
- **Reconnexion Bluetooth silencieuse** : détection et reconnexion automatique du home trainer et de la ceinture cardiaque.
- **Fantômes & lièvres** : affrontez votre meilleur chrono précédent sur chaque parcours ou un lièvre réglable.
- **Automatisation Antigravity** : CLI `veloway-cli` et skill Antigravity inclus pour générer ou télécharger de nouveaux parcours en demandant simplement en français.

## Licence

MIT
