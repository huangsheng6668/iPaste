# iPaste

> Un gestionnaire de presse-papiers de bureau local-first et pensé pour le clavier, qui transforme les copies temporaires en éléments de workflow consultables, organisés et réutilisables.

**Langues:** [English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | Français | [Deutsch](README.de.md)


iPaste vit dans la zone de notification et enregistre l'historique du presse-papiers localement. Ouvrez le panneau avec un raccourci global, recherchez du contenu précédent, appuyez sur Enter pour coller, ou enregistrez les extraits utilisés fréquemment dans des catégories pour les réutiliser durablement.

Il est conçu pour les personnes qui passent toute la journée entre messageries, navigateurs, terminaux, outils de design, notes et éditeurs de code. Liens, commandes, valeurs de couleur, prompts, modèles de réponse et texte de captures d'écran n'ont pas besoin de disparaître dans des fichiers temporaires ou d'anciens fils de discussion.

![iPaste desktop preview](docs/assets/ipaste-app-preview.jpg)

## Features

- Local-first: l'historique du presse-papiers est stocké dans une base SQLite locale sur l'appareil actuel.
- Accès rapide: ouvrez le panneau avec <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd>, ou personnalisez le raccourci dans les paramètres.
- Plusieurs types de contenu: texte, liens, couleurs, extraits HTML, images et entrées de fichiers du presse-papiers.
- Recherche et navigation au clavier: optimisé pour retrouver rapidement, sélectionner et coller avec Enter.
- Catégories enregistrées: conservez des extraits réutilisables pour du code, des commandes, des adresses, des modèles de réponse, des prompts et plus encore.
- Visionneuse d'images: prévisualisez, zoomez, faites pivoter, recopiez dans le presse-papiers et extrayez du texte avec l'OCR.
- Copie par ajout: fusionnez temporairement plusieurs copies de texte en un seul extrait pendant que vous rassemblez du contenu.
- Synchronisation entre appareils : appariez deux appareils via Internet en échangeant un ticket d'invitation à usage unique — le contenu du presse-papiers est transmis directement et chiffré de bout en bout (QUIC + perçage NAT, retransmis sous forme chiffrée par un relais si le perçage échoue), sans compte cloud ; gestion multi-appareils, révocation et reconnexion automatique incluses.
- Préférences configurables: durée de conservation, disposition du panneau, comportement d'ouverture par défaut, raccourci global, langue et mode OCR.
- Synchronisation autohébergée facultative: synchronise uniquement les catégories enregistrées et le contenu textuel enregistré; l'historique brut du presse-papiers reste local.
- iPaste vérifie la signature et la version des mises à jour distribuées via GitHub Releases ou Cloudflare R2.

## Download

Téléchargez la dernière version depuis [Releases](https://github.com/huangsheng6668/iPaste/releases/latest).

Cibles de la version actuelle:

| Platform | Architecture | Notes |
| --- | --- | --- |
| Windows | x64 | Rust + GPUI (NSIS) |
| macOS | Apple Silicon | Le collage automatique nécessite l'autorisation Accessibilité. |
| macOS | Intel | Le collage automatique nécessite l'autorisation Accessibilité. |

### Autorisations macOS

Sous macOS, autorisez iPaste dans les réglages d’accessibilité, puis relancez l’application pour activer le collage automatique.

## Quick Start

1. Lancez iPaste. Il reste dans la zone de notification et commence à écouter le presse-papiers.
2. Copiez du texte, des liens, des couleurs ou des images comme d'habitude.
3. Appuyez sur <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> ou <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> pour ouvrir le panneau.
4. Recherchez, sélectionnez un élément, puis appuyez sur Enter pour le coller dans l'application active.
5. Enregistrez le contenu réutilisable à long terme dans des catégories et organisez-le autour de votre workflow.

Le collage automatique sur macOS nécessite l'autorisation Accessibilité. L'OCR d'image sur Windows nécessite de télécharger les modèles PaddleOCR depuis Settings.

## Privacy And Data

iPaste est local-first par défaut.

- La synchronisation auto-hébergée exclut l’historique automatique. Les appareils associés peuvent recevoir automatiquement les nouveaux éléments.
- Les données locales sont stockées dans une base SQLite sous le répertoire de données d'application du système.
- La synchronisation entre appareils transfère le contenu directement entre vos propres appareils via Internet. La confiance est établie par un ticket d'invitation à usage unique ; le transport est chiffré de bout en bout via QUIC TLS (perçage NAT ; un relais ne retransmet que du texte chiffré en cas d'échec) ; aucun compte cloud n'est nécessaire.
- Lorsque la synchronisation cloud est activée, seules les catégories et les entrées enregistrées de texte, lien, couleur et HTML sont synchronisées.
- Les extraits d'image et de fichier sont actuellement exclus de la charge utile de synchronisation cloud.
- La synchronisation cloud nécessite votre propre adresse d'API et votre propre clé d'API.
- L'updater vérifie les artefacts de version signés avant l'installation.

Si votre presse-papiers contient souvent des mots de passe, clés, données client ou contenus internes à l'entreprise, confirmez les règles de sécurité de votre équipe avant d'utiliser un gestionnaire de presse-papiers.

## Platform Support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS | Supported | Sous macOS, autorisez iPaste dans les réglages d’accessibilité, puis relancez l’application pour activer le collage automatique. |
| Windows | Supported | L'OCR utilise des modèles PaddleOCR téléchargeables. |
| Linux | Not supported yet | Aucune version officielle ni validation complète pour le moment. |

## Development

iPaste utilise Rust, GPUI et SQLite. L’aperçu utilise des données de démonstration isolées. Le lancement sans option ouvre votre profil habituel.

[Rust 1.95.0](.github/workflows/ci.yml) · Windows (MSVC, SDK, LLVM) · macOS (Xcode Command Line Tools)

```bash
cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo
cargo build --locked --release -p ipaste-gpui --bin ipaste-gpui
```

[GPUI](apps/ipaste-gpui/) · [Manga-OCR](apps/mocr-engine/) · [Rust crates](crates/) · [README (English)](README.md#development)

## How It Works

### Clipboard Capture

Rust enregistre les éléments dans SQLite et actualise le panneau GPUI. Les doublons textuels sont éliminés et les images sont conservées dans le dossier de données local.

### Applying Snippets

Lors du collage depuis iPaste, l'application réécrit l'extrait sélectionné dans le presse-papiers du système, puis déclenche le raccourci de collage de la plateforme. Le collage direct sur macOS nécessite l'autorisation Accessibilité.

### Saved Categories

Les éléments d'historique et les éléments de catégories enregistrées sont deux concepts différents. Les éléments d'historique expirent selon la politique de conservation. Les éléments de catégories enregistrées sont des instantanés explicites conservés jusqu'à leur suppression.

### Cloud Sync

L'application de bureau peut se connecter à une iPaste sync API autohébergée en utilisant une adresse d'API et une clé d'API dans Preferences. Le périmètre de synchronisation inclut les catégories et les éléments de catégorie enregistrés de type texte. Le code source du service de synchronisation sera publié en open source lorsqu'il sera prêt.

### Synchronisation entre appareils

Deux instances d'iPaste s'apparient en échangeant un ticket d'invitation à usage unique : un appareil crée l'invitation, l'autre rejoint avec le ticket, et les deux parties confirment avant tout transfert. Les appareils se connectent directement via Internet sur QUIC (perçage NAT ; un relais ne retransmet que du texte chiffré en cas d'échec) ; les clips et des catégories entières circulent entre appareils appairés, et une catégorie absente chez le destinataire est créée automatiquement. Les appareils appairés peuvent être gérés ou révoqués à tout moment, et les connexions se rétablissent automatiquement après une coupure. La capture peut aussi déclencher une synchronisation automatique : les clips de type texte sont poussés automatiquement, les images et les fichiers s'envoient manuellement, avec un réglage par appareil ou une désactivation globale.

### Image OCR

Sous Windows, vous pouvez utiliser PaddleOCR ou un service compatible avec OpenAI. Vision, Manga-OCR et les anciennes actions rapides ne sont pas encore disponibles dans GPUI.

## Contributing

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm ci
npm run lint
npm run test:scripts
```

Veuillez garder le projet local-first, respectueux de la vie privée et prudent avec tout changement qui synchronise des données utilisateur. Pour les fonctionnalités plus importantes, ouvrez d'abord une Issue afin de discuter des limites et du design d'interaction.

## License

Ce projet est sous licence Apache License 2.0. Consultez [LICENSE](LICENSE) et [NOTICE](NOTICE).

Lors de la redistribution, conservez la licence, le copyright et les informations NOTICE; les fichiers modifiés doivent documenter leurs changements.
