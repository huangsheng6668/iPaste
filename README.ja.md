# iPaste

> ローカルファーストでキーボード操作に強いデスクトップ向けクリップボードマネージャー。一時的なコピーを、検索でき、整理でき、再利用できるワークフローの部品に変えます。

**言語:** [English](README.md) | [简体中文](README.zh-CN.md) | 日本語 | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)



iPaste はシステムトレイに常駐し、クリップボード履歴をローカルに記録します。グローバルショートカットでパネルを開き、過去の内容を検索し、Enter で貼り付けたり、よく使うスニペットをカテゴリに保存して長期的に再利用できます。

チャット、ブラウザ、ターミナル、デザインツール、ノート、コードエディタを一日中行き来する人のために作られています。リンク、コマンド、カラー値、プロンプト、返信テンプレート、スクリーンショット内のテキストを、一時ファイルや古いチャットスレッドに埋もれさせる必要はありません。

![iPaste desktop preview](docs/assets/ipaste-app-preview.jpg)

## Features

- ローカルファースト: クリップボード履歴は現在のデバイス上のローカル SQLite データベースに保存されます。
- すばやいアクセス: <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> でパネルを開けます。ショートカットは設定で変更できます。
- 複数のコンテンツタイプ: テキスト、リンク、カラー、HTML スニペット、画像、ファイルのクリップボード項目に対応します。
- 検索とキーボードフロー: すばやい検索、選択、Enter での貼り付けに最適化されています。
- 保存カテゴリ: コード、コマンド、住所、返信テンプレート、プロンプトなど、再利用するスニペットを保存できます。
- 画像ビューア: プレビュー、ズーム、回転、クリップボードへのコピー、OCR によるテキスト抽出に対応します。
- 追記コピー: 資料を集める間、複数回コピーしたテキストを一つのスニペットに一時的に結合できます。
- クロスデバイス同期: 2 台のデバイスが使い捨ての招待チケットを交換するだけでインターネット経由で信頼関係を築き、クリップボードの内容をエンドツーエンド暗号化で直接送受信できます（QUIC + NAT ホールパンチ、失敗時はリレーが暗号文のみ中継）。クラウドアカウント不要で、複数デバイスの管理・取り消し・自動再接続に対応します。
- 設定可能な環境設定: 保持期間、パネルレイアウト、既定の起動動作、グローバルショートカット、言語、OCR モードを設定できます。
- 任意のセルフホスト同期: 保存カテゴリと保存済みのテキスト系コンテンツのみを同期し、生のクリップボード履歴はローカルに残します。
- GitHub Releases または Cloudflare R2 で配信される更新の署名とバージョンを検証します。

## Download

最新ビルドは [Releases](https://github.com/huangsheng6668/iPaste/releases/latest) からダウンロードできます。

現在のリリース対象:

| Platform | Architecture | Notes |
| --- | --- | --- |
| Windows | x64 | Rust + GPUI (NSIS) |
| macOS | Apple Silicon | 自動貼り付けにはアクセシビリティ権限が必要です。 |
| macOS | Intel | 自動貼り付けにはアクセシビリティ権限が必要です。 |

### macOS の権限について

macOS で自動ペーストを使うには、アクセシビリティ設定で iPaste を許可し、アプリを再起動してください。

## Quick Start

1. iPaste を起動します。トレイに常駐し、クリップボードの監視を開始します。
2. いつもどおりテキスト、リンク、カラー、画像をコピーします。
3. <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> または <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> を押してパネルを開きます。
4. 検索して項目を選択し、Enter を押してアクティブなアプリに貼り付けます。
5. 長期的に再利用する内容はカテゴリに保存し、自分のワークフローに合わせて整理します。

macOS での自動貼り付けにはアクセシビリティ権限が必要です。Windows で画像 OCR を使うには、Settings から PaddleOCR モデルをダウンロードする必要があります。

## Privacy And Data

iPaste は既定でローカルファーストです。

- セルフホストの同期には自動履歴が含まれません。ペアリングしたデバイスには新しい項目を自動送信できます。
- ローカルデータはシステムのアプリデータディレクトリ内の SQLite データベースに保存されます。
- クロスデバイス同期は、自分のデバイス間でインターネット経由の直接転送を行います。信頼は使い捨ての招待チケットで確立し、通信は QUIC TLS によるエンドツーエンド暗号化で保護されます（NAT ホールパンチ失敗時はリレーが暗号文のみ中継）。クラウドアカウントは不要です。
- クラウド同期を有効にした場合、カテゴリと保存済みのテキスト、リンク、カラー、HTML 項目のみが同期されます。
- 画像とファイルのスニペットは、現在クラウド同期のペイロードから除外されています。
- クラウド同期には、自分で用意した API アドレスと API キーが必要です。
- updater はインストール前に署名済みリリース成果物を検証します。

クリップボードにパスワード、キー、顧客データ、社内コンテンツが頻繁に含まれる場合は、クリップボードマネージャーを使用する前にチームのセキュリティルールを確認してください。

## Platform Support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS | Supported | macOS で自動ペーストを使うには、アクセシビリティ設定で iPaste を許可し、アプリを再起動してください。 |
| Windows | Supported | OCR はダウンロード可能な PaddleOCR モデルを使用します。 |
| Linux | Not supported yet | 現時点では公式リリースも完全な検証もありません。 |

## Development

iPaste は Rust、GPUI、SQLite を使用します。プレビューでは隔離したサンプルデータを使用します。引数なしで起動すると通常のプロファイルを使用します。

[Rust 1.95.0](.github/workflows/ci.yml) · Windows (MSVC, SDK, LLVM) · macOS (Xcode Command Line Tools)

```bash
cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo
cargo build --locked --release -p ipaste-gpui --bin ipaste-gpui
```

[GPUI](apps/ipaste-gpui/) · [Manga-OCR](apps/mocr-engine/) · [Rust crates](crates/) · [README (English)](README.md#development)

## How It Works

### Clipboard Capture

Rust 側でデータを SQLite に保存し、GPUI パネルを更新します。テキストは内容で重複を排除し、画像はローカルのデータフォルダーに保存します。

### Applying Snippets

iPaste から貼り付けると、アプリは選択したスニペットをシステムクリップボードへ書き戻し、その後プラットフォームの貼り付けショートカットを実行します。macOS での直接貼り付けにはアクセシビリティ権限が必要です。

### Saved Categories

履歴項目と保存カテゴリ項目は別の概念です。履歴項目は保持ポリシーに従って期限切れになります。保存カテゴリ項目は明示的に保存されたスナップショットで、削除するまで保持されます。

### Cloud Sync

デスクトップアプリは、Preferences で API アドレスと API キーを設定して、セルフホストの iPaste sync API に接続できます。同期範囲にはカテゴリと保存済みのテキスト系カテゴリ項目が含まれます。同期サービスのソースは準備ができ次第オープンソース化されます。

### クロスデバイス同期

2 台の iPaste は使い捨ての招待チケットでペアリングします。片方のデバイスが招待を作成し、もう片方がチケットで参加し、転送の前に両側が確認します。デバイス間は QUIC でインターネット経由の直接接続となり（NAT ホールパンチ失敗時はリレーが暗号文のみ中継）、クリップとカテゴリ全体がエンドツーエンド暗号化で直接やり取りされ、受け取り側に存在しないカテゴリは自動的に作成されます。ペア済みデバイスはいつでも管理・取り消しでき、切断後は自動で再接続します。キャプチャと同時の自動同期にも対応し、テキスト系クリップは自動プッシュ、画像とファイルは手動送信で、デバイスごとの調整や一括オフも可能です。

### Image OCR

Windows では PaddleOCR と OpenAI 互換のサービスが利用できます。Vision、Manga-OCR、旧クイックアクションは GPUI ではまだ利用できません。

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

プロジェクトをローカルファースト、プライバシー重視に保ち、ユーザーデータを同期する変更には慎重に対応してください。大きな機能については、まず Issue を開いて境界とインタラクション設計を相談してください。

## License

このプロジェクトは Apache License 2.0 の下でライセンスされています。詳しくは [LICENSE](LICENSE) と [NOTICE](NOTICE) を参照してください。

再配布する場合は、ライセンス、著作権、NOTICE 情報を保持してください。変更したファイルには変更内容を記録する必要があります。
