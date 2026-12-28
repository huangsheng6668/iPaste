# iPaste

> A local-first, keyboard-friendly desktop clipboard manager that turns temporary copies into searchable, organized, reusable workflow pieces.

**Languages:** English | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

iPaste lives in your system tray and records clipboard history locally. Open the panel with a global shortcut, search previous content, press Enter to paste, or save frequently used snippets into categories for long-term reuse.

It is built for people who move between chat, browsers, terminals, design tools, notes, and code editors all day. Links, commands, color values, prompts, reply templates, and screenshot text do not need to disappear into temporary files or old chat threads.

![iPaste desktop preview](docs/assets/ipaste-app-preview.jpg)

## Features

> iPaste now runs on GPUI. Local image OCR and screenshot capture currently require Windows. macOS Vision, Manga-OCR and legacy Quick Actions are unavailable. See the [migration checklist](docs/gpui-stabilization-plan.md).

- Local first: clipboard history is stored in a local SQLite database on the current device.
- Open the panel with `Cmd+Shift+V` on macOS or `Ctrl+Shift+V` on Windows. Change the shortcut in Settings.
- Multiple content types: text, links, colors, HTML snippets, images, and file clipboard entries.
- Search and keyboard flow: optimized for quick lookup, selection, and Enter-to-paste.
- Saved categories: keep reusable snippets for code, commands, addresses, reply templates, prompts, and more.
- On Windows, press `Ctrl+Shift+O` to select a screen region and view recognized text in a separate window.
- Image viewer: preview, zoom, rotate, copy back to the clipboard, and extract text with OCR.
- Choose PaddleOCR on Windows or an OpenAI-compatible vision endpoint.
- Append copy: temporarily merge several text copies into one snippet while gathering material.
- Cross-device sync: pair two devices across the internet by exchanging a one-time invite ticket — clipboard content travels directly between them with end-to-end encryption (QUIC + NAT hole punching, relayed as ciphertext when punching fails); no cloud account needed, with multi-device management, revocation, and automatic reconnection.
- Configurable preferences: retention period, panel layout, default open behavior, global shortcuts (panel & OCR), language, and OCR engines.
- Optional self-hosted sync: sync only saved categories and saved text-like content; raw clipboard history stays local.
- The updater checks signatures and versions for packages distributed through GitHub Releases or Cloudflare R2.

## Download

Download the latest build from [Releases](https://github.com/huangsheng6668/iPaste/releases/latest).

Current release targets:

| Platform | Architecture | Notes |
| --- | --- | --- |
| Windows | x64 | Native GPUI installer. WebView2 is unnecessary. |
| macOS | Apple Silicon | Auto paste requires Accessibility permission. |
| macOS | Intel | Auto paste requires Accessibility permission. |

The current release targets macOS and Windows.

### macOS: "iPaste is damaged and can't be opened"

The macOS installers are not notarized by Apple yet, so Gatekeeper may block the app when it is first downloaded from a browser, showing "iPaste is damaged and can't be opened. You should move it to the Trash."

The app itself is fine. Install it with the one-click script, which copies the app to /Applications and removes the quarantine flag:

```bash
bash <(curl -fsSL https://github.com/huangsheng6668/iPaste/releases/latest/download/install-macos.sh)
```

Or remove the flag manually after dragging the app to /Applications:

```bash
xattr -dr com.apple.quarantine /Applications/iPaste.app
```

If you already have iPaste installed, use **Check for Updates** inside the app — update packages are not affected by Gatekeeper.

### macOS permissions

To paste automatically, enable iPaste under **System Settings → Privacy & Security → Accessibility**. Quit and relaunch the app. If the grant stops working after an update, remove iPaste from the list and add it again.

## Quick Start

1. Launch iPaste. It stays in the tray and starts listening to the clipboard.
2. Copy text, links, colors, or images as usual.
3. Press <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> or <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> to open the panel.
4. Search, select an item, and press Enter to paste it back into the active app.
5. On Windows, press `Ctrl+Shift+O` to select a screen region and recognize its text.
6. Save long-term reusable content into categories and organize it around your workflow.

Local OCR on Windows requires a PaddleOCR model installed from Settings.

In the Windows GPUI app, Settings → OCR manages Fast and Best models separately. Select Cancel to stop a download. Switching precision or closing Settings also requests cancellation. A network request in progress may need to return or time out first. Delete affects only the selected mode. Press Esc to dismiss the confirmation.

## Privacy And Data

iPaste is local-first by default.

- Self-hosted cloud sync excludes clipboard history. Paired devices can receive clips automatically if you enable that option.
- Local data is stored in a SQLite database under the system app data directory.
- Cross-device sync transfers content directly between your own devices across the internet. Trust is established with a one-time invite ticket; transport is end-to-end encrypted via QUIC TLS (NAT hole punching, with a relay forwarding only ciphertext when punching fails); no cloud account is involved.
- When cloud sync is enabled, only categories and saved text, link, color, and HTML entries are synced.
- Image and file snippets are currently excluded from the cloud sync payload.
- Cloud sync requires your own API address and API key.
- The updater verifies signed release artifacts before installation.

If your clipboard often contains passwords, keys, client data, or internal company content, confirm your team security rules before using any clipboard manager.

## Platform Support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS | Supported | Auto paste requires Accessibility permission. |
| Windows | Supported | Downloadable Fast and Best PaddleOCR models. |
| Linux | Not supported yet | No official release or full validation at the moment. |

## Development

The desktop app uses Rust, GPUI and SQLite. Use the Rust toolchain pinned in [CI](.github/workflows/ci.yml) (1.95.0), MSVC Build Tools, Windows SDK and LLVM on Windows, or Xcode Command Line Tools on macOS. The first build may download native dependencies.

Run these from the repository root. Preview mode uses isolated data and leaves your clipboard, credentials and global shortcuts alone. Running the app without preview flags opens the production profile.

```bash
cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo
cargo build --locked --release -p ipaste-gpui --bin ipaste-gpui
```

Node.js 22 and npm are used for release tooling, tests and benchmark fixtures. After `npm ci`, `npm run dev` opens an isolated preview and `npm run build` builds the release binary. Stable packages still use the CLI signer to support installed clients.

| Path | Responsibility |
| --- | --- |
| [apps/ipaste-gpui](apps/ipaste-gpui/) | Windows, keyboard input, state and desktop services |
| [apps/mocr-engine](apps/mocr-engine/) | Separate Manga-OCR process with the optional `onnx` feature |
| [crates](crates/) | Core data, platform integration, OCR, sync and signed updates |
| [assets/icons](assets/icons/) | App, tray and installer icons |
| [scripts](scripts/) | Release tooling, model assets and benchmarks |

### Rust build storage

Run daily builds and tests at the workspace root. The desktop app and the OCR process share `target/`. Repeating a command reuses compiled dependencies.
Different toolchains, targets and feature combinations can produce separate sets
of artifacts.

```bash
cargo build --locked -p ipaste-gpui --bin ipaste-gpui
cargo test --locked --workspace
```

Development and test builds disable incremental compilation and keep line
tables for workspace code. Rebuilding after edits can take longer. For local
variable inspection, set `CARGO_PROFILE_DEV_DEBUG=2` for the current shell.
Release settings are independent.

After switching branches or toolchains, stop all builds and preview cleanup with
`cargo clean --profile dev --dry-run`. Omit `--dry-run` to clear the cache. This also
removes Debug executables and downloads made by build scripts. Keep the cache
when offline, as Windows builds may need to download MNN again.

## How It Works

### Clipboard Capture

The Rust service normalizes clipboard content, writes it to SQLite and refreshes the GPUI panel. Text entries are deduplicated by content hash. Images stay in the local app data directory.

### Applying Snippets

When pasting from iPaste, the app writes the selected snippet back to the system clipboard, then triggers the platform paste shortcut. Direct paste on macOS requires Accessibility permission.

### GPUI panel and windows

- The global shortcut hides a foreground panel. If the panel is in the background, the shortcut brings it forward with the current search and selection intact. Clicking back into the panel without a confirmed paste destination falls back to copying.
- Choose **Settings → General → Open Behavior → Last Used** to return to the last category when you reopen the panel. This choice of category lasts until you quit iPaste. If the category is gone, the panel opens History.
- Opening Settings, device sync or Updates again brings the existing window forward. Leaving Settings while recording a shortcut cancels recording and restores global shortcuts. If the tray icon cannot be created, closing all windows quits iPaste.

### GPUI capture and login settings

- Select **Pause** on the main panel, use the tray menu, or press `Ctrl/Cmd+Shift+P` to pause or resume capture. Pausing ends Append Copy and survives closing and reopening the panel. Resuming skips clipboard content from the pause. Paired devices cannot retrieve that content while iPaste waits to detect a new copy. Restarting the app enables capture again.
- Use **Settings → General → Start at login** to start iPaste in the tray when you sign in. Isolated previews leave system login items untouched.

### GPUI image recognition

On Windows, open the image viewer and choose **Local OCR** or press `O` to recognize the entire image in its current orientation. Zooming and panning do not crop the input. **Cloud OCR** sends the image to the OCR service configured in Settings. Choose **Copy** in the results window to write the recognized text to the clipboard.

### Saved Categories

In the GPUI panel, select a history item and choose **Save to…** or press `Ctrl/Cmd+S`. Pick a category or create one. Each category keeps one copy per distinct item. The copy survives deletion or expiry of the original. **Remove** only removes the copy in the selected category.

- Choose **Categories** or press `Ctrl/Cmd+Shift+M` to see all categories. Use the arrow keys to select, Enter to open, E to rename or recolor, and `Ctrl/Cmd+Up/Down` to reorder.
- Press `Ctrl/Cmd+N` to create a category. While editing, press Tab to cycle colors, Enter to save, or Esc to go back.
- Press `Ctrl/Cmd+P` to pin or unpin the selected item. Pinned history items are exempt from automatic expiry. Category copies can be pinned independently.

### Cloud Sync

The desktop app can connect to a self-hosted iPaste sync API using an API address and API key in Preferences. Sync scope includes categories and saved text-like category items. The sync service source will be open-sourced when it is ready.

### Cross-Device Sync

In the GPUI panel, select a history item or category copy, then choose **Send…** or press `Ctrl/Cmd+Shift+S`. Select one online paired device and press Enter or choose **Send**. Press R to refresh the device list. The queue status confirms local acceptance only. Check the receiving device to confirm delivery. The GPUI picker sends one item at a time. You can manage existing devices while waiting for pairing approval and continue using them once pairing completes.

To pair, create an invitation on one device and accept it on the other. Both sides confirm before transfer. You can revoke a pairing or turn off automatic sending for one device or all devices.

### Screenshot OCR

On Windows, press `Ctrl+Shift+O` and drag to capture a region. Screenshot OCR copies the result automatically unless you copied something else in the meantime. Change the language or engine in the results window to retry the same image. Cloud OCR sends the image to your configured endpoint.

## Contributing

Please run these checks before submitting changes.

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm ci
npm run lint
npm run test:scripts
```

Please keep the project local-first, privacy-conscious, and careful around any change that syncs user data. For larger features, open an issue first to discuss boundaries and interaction design.

## License

This project is licensed under Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

When redistributing, keep the license, copyright, and NOTICE information; modified files must document their changes.
