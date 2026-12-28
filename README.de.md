# iPaste

> Ein local-first, tastaturfreundlicher Desktop-Clipboard-Manager, der temporäre Kopien in durchsuchbare, organisierte und wiederverwendbare Workflow-Bausteine verwandelt.

**Sprachen:** [English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | Deutsch


iPaste lebt in der Systemablage und speichert den Clipboard-Verlauf lokal. Öffne das Panel mit einem globalen Shortcut, suche frühere Inhalte, drücke Enter zum Einfügen oder speichere häufig genutzte Snippets in Kategorien, um sie langfristig wiederzuverwenden.

Es ist für Menschen gebaut, die den ganzen Tag zwischen Chat, Browsern, Terminals, Design-Tools, Notizen und Code-Editoren wechseln. Links, Befehle, Farbwerte, Prompts, Antwortvorlagen und Screenshot-Text müssen nicht in temporären Dateien oder alten Chat-Verläufen verschwinden.

![iPaste desktop preview](docs/assets/ipaste-app-preview.jpg)

## Features

- Local-first: Der Clipboard-Verlauf wird in einer lokalen SQLite-Datenbank auf dem aktuellen Gerät gespeichert.
- Schneller Zugriff: Öffne das Panel mit <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> oder passe den Shortcut in den Einstellungen an.
- Mehrere Inhaltstypen: Text, Links, Farben, HTML-Snippets, Bilder und Datei-Clipboard-Einträge.
- Suche und Tastaturfluss: Optimiert für schnelles Nachschlagen, Auswählen und Einfügen mit Enter.
- Gespeicherte Kategorien: Bewahre wiederverwendbare Snippets für Code, Befehle, Adressen, Antwortvorlagen, Prompts und mehr auf.
- Bildbetrachter: Vorschau, Zoom, Drehen, Zurückkopieren in das Clipboard und Textextraktion mit OCR.
- Anhängendes Kopieren: Führe mehrere Textkopien vorübergehend zu einem Snippet zusammen, während du Material sammelst.
- Geräteübergreifende Synchronisierung: Koppeln Sie zwei Geräte über das Internet, indem Sie ein einmaliges Einladungs-Token austauschen – Inhalte der Zwischenablage werden direkt und Ende-zu-Ende-verschlüsselt übertragen (QUIC + NAT-Durchbruch; schlägt er fehl, leitet ein Relay nur Chiffrat weiter), ohne Cloud-Konto; mit Verwaltung mehrerer Geräte, Widerruf und automatischer Wiederverbindung.
- Konfigurierbare Einstellungen: Aufbewahrungsdauer, Panel-Layout, Standard-Öffnungsverhalten, globaler Shortcut, Sprache und OCR-Modus.
- Optionale selbst gehostete Synchronisierung: Synchronisiert nur gespeicherte Kategorien und gespeicherte textähnliche Inhalte; der rohe Clipboard-Verlauf bleibt lokal.
- iPaste prüft die Signatur und die Version von Updates aus GitHub Releases oder Cloudflare R2.

## Download

Lade den neuesten Build über [Releases](https://github.com/huangsheng6668/iPaste/releases/latest) herunter.

Aktuelle Release-Ziele:

| Platform | Architecture | Notes |
| --- | --- | --- |
| Windows | x64 | Rust + GPUI (NSIS) |
| macOS | Apple Silicon | Automatisches Einfügen erfordert die Bedienungshilfen-Berechtigung. |
| macOS | Intel | Automatisches Einfügen erfordert die Bedienungshilfen-Berechtigung. |

### macOS-Berechtigungen

Aktiviere unter macOS die Bedienungshilfen für iPaste, um automatisch einzufügen. Starte die App danach neu.

## Quick Start

1. Starte iPaste. Es bleibt in der Ablage und beginnt, das Clipboard zu überwachen.
2. Kopiere Text, Links, Farben oder Bilder wie gewohnt.
3. Drücke <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> oder <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd>, um das Panel zu öffnen.
4. Suche, wähle einen Eintrag aus und drücke Enter, um ihn zurück in die aktive App einzufügen.
5. Speichere langfristig wiederverwendbare Inhalte in Kategorien und organisiere sie passend zu deinem Workflow.

Automatisches Einfügen unter macOS erfordert die Bedienungshilfen-Berechtigung. Bild-OCR unter Windows erfordert das Herunterladen der PaddleOCR-Modelle aus Settings.

## Privacy And Data

iPaste ist standardmäßig local-first.

- Die selbst gehostete Synchronisierung enthält keinen automatischen Verlauf. Gekoppelte Geräte können neue Einträge automatisch empfangen.
- Lokale Daten werden in einer SQLite-Datenbank im App-Datenverzeichnis des Systems gespeichert.
- Die geräteübergreifende Synchronisierung überträgt Inhalte direkt zwischen Ihren eigenen Geräten über das Internet. Vertrauen wird durch ein einmaliges Einladungs-Token hergestellt; die Übertragung ist per QUIC TLS Ende-zu-Ende-verschlüsselt (NAT-Durchbruch; schlägt er fehl, leitet ein Relay nur Chiffrat weiter); ein Cloud-Konto ist nicht erforderlich.
- Wenn Cloud-Sync aktiviert ist, werden nur Kategorien sowie gespeicherte Text-, Link-, Farb- und HTML-Einträge synchronisiert.
- Bild- und Datei-Snippets sind derzeit von der Cloud-Sync-Nutzlast ausgeschlossen.
- Cloud-Sync erfordert deine eigene API-Adresse und deinen eigenen API-Schlüssel.
- Der updater prüft signierte Release-Artefakte vor der Installation.

Wenn dein Clipboard häufig Passwörter, Schlüssel, Kundendaten oder interne Unternehmensinhalte enthält, bestätige die Sicherheitsregeln deines Teams, bevor du einen Clipboard-Manager verwendest.

## Platform Support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS | Supported | Aktiviere unter macOS die Bedienungshilfen für iPaste, um automatisch einzufügen. Starte die App danach neu. |
| Windows | Supported | OCR nutzt herunterladbare PaddleOCR-Modelle. |
| Linux | Not supported yet | Derzeit gibt es kein offizielles Release und keine vollständige Validierung. |

## Development

iPaste nutzt Rust, GPUI und SQLite. Die Vorschau verwendet isolierte Beispieldaten. Ohne Vorschauoption startet die App mit deinem normalen Profil.

[Rust 1.95.0](.github/workflows/ci.yml) · Windows (MSVC, SDK, LLVM) · macOS (Xcode Command Line Tools)

```bash
cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo
cargo build --locked --release -p ipaste-gpui --bin ipaste-gpui
```

[GPUI](apps/ipaste-gpui/) · [Manga-OCR](apps/mocr-engine/) · [Rust crates](crates/) · [README (English)](README.md#development)

## How It Works

### Clipboard Capture

Rust speichert Einträge in SQLite und aktualisiert das GPUI-Panel. Texte werden anhand ihres Inhalts dedupliziert. Bilder bleiben im lokalen Datenverzeichnis.

### Applying Snippets

Beim Einfügen aus iPaste schreibt die App das ausgewählte Snippet zurück in das System-Clipboard und löst anschließend den Einfüge-Shortcut der Plattform aus. Direktes Einfügen unter macOS erfordert die Bedienungshilfen-Berechtigung.

### Saved Categories

Verlaufseinträge und gespeicherte Kategorieeinträge sind unterschiedliche Konzepte. Verlaufseinträge laufen gemäß der Aufbewahrungsrichtlinie ab. Gespeicherte Kategorieeinträge sind explizite Snapshots, die erhalten bleiben, bis du sie löschst.

### Cloud Sync

Die Desktop-App kann sich über eine API-Adresse und einen API-Schlüssel in Preferences mit einer selbst gehosteten iPaste sync API verbinden. Der Synchronisierungsumfang umfasst Kategorien und gespeicherte textähnliche Kategorieeinträge. Der Quellcode des Synchronisierungsdienstes wird open source veröffentlicht, sobald er bereit ist.

### Geräteübergreifende Synchronisierung

Zwei iPaste-Instanzen koppeln sich durch den Austausch eines einmaligen Einladungs-Tokens: Ein Gerät erstellt die Einladung, das andere tritt mit dem Token bei, und beide Seiten bestätigen vor jeder Übertragung. Die Geräte verbinden sich direkt über das Internet per QUIC (NAT-Durchbruch; schlägt er fehl, leitet ein Relay nur Chiffrat weiter); Clips und ganze Kategorien fließen zwischen gekoppelten Geräten, und eine auf der Empfängerseite fehlende Kategorie wird automatisch erstellt. Gekoppelte Geräte lassen sich jederzeit verwalten oder widerrufen, und Verbindungen bauen sich nach Trennungen automatisch wieder auf. Zusätzlich wird beim Erfassen automatisch synchronisiert: Textähnliche Clips werden automatisch gepusht, Bilder und Dateien manuell gesendet, anpassbar pro Gerät oder global deaktivierbar.

### Image OCR

Unter Windows stehen PaddleOCR und OpenAI-kompatible Dienste zur Verfügung. Vision, Manga-OCR und die früheren Schnellaktionen sind in GPUI noch nicht verfügbar.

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

Bitte halte das Projekt local-first, datenschutzbewusst und vorsichtig bei jeder Änderung, die Nutzerdaten synchronisiert. Öffne für größere Funktionen zuerst ein Issue, um Grenzen und Interaktionsdesign zu besprechen.

## License

Dieses Projekt ist unter der Apache License 2.0 lizenziert. Siehe [LICENSE](LICENSE) und [NOTICE](NOTICE).

Bei der Weiterverteilung müssen Lizenz, Copyright und NOTICE-Informationen erhalten bleiben; geänderte Dateien müssen ihre Änderungen dokumentieren.
