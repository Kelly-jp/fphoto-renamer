# fphoto-renamer リリースノート

## 未リリース

## v0.5.10 (2026-12-26)

### 修正と改善

- JPG・RAW・XMPの探索に失敗した場合や、必要なファイルを開けないなどのI/Oエラーが発生した場合は、対象のパスと原因を表示してリネームを中止するよう改善。探索が正常に完了して対応するRAW・XMPが見つからない場合は、従来どおりJPGの情報を使用
- 再帰探索では、対応するJPGのある相対フォルダとその祖先にRAWの探索範囲を絞り、深い階層でも同時に開くフォルダの数を制限
- 探索先の内部で見つかったシンボリックリンクの参照先は探索・リネームせず、探索中のフォルダやファイルの置換を検出した場合は処理を中止（Windowsではファイル識別情報も使用）
- GUIで探索エラーの詳細を表示
- 同梱ExifToolを13.70に更新。公開されているSHA-256を照合してから配布用アーカイブを展開し、WindowsでのZIP展開処理を修正

### 開発・配布

- Tauri 2.13.1、jiff 1.1.1、walkdir 3.1.1、Playwrightなどの依存関係を更新
- macOS・Windowsの配布用ビルド、macOSの署名検証、成果物のハッシュ検証を強化。4つの配布ファイルに対応する`SHA256SUMS`を追加し、公開前にリリースの下書きを確認する方式に変更
- 深い階層、アクセス制限、リンクや探索中の置換などの回帰テストを追加
- Dependabotを導入し、Cargo、GitHub Actions、GUIテストのnpm依存関係を定期的に確認

## v0.5.9 (2026-12-23)

### 変更点

- X-T6の撮って出しJPG・RAFとLightroomの書き出しJPG（仮想コピーを含む）で、`FORTE CHROME` を認識し、`{film_sim}` を `FORTE-CHROME` としてファイル名に反映
- 配布が取り下げられた `serde` 関連3パッケージを `1.0.230` に更新

## v0.5.8 (2026-12-07)

### 変更点

- Lightroomで選択した `BLEACH BYPASS` などのプロファイルをJPG・DNGの内蔵XMPから取得し、基本プロファイルより優先
- 開発用ビルドのデバッグ情報を行番号テーブルに絞り、生成物を軽量化
- `serde_json` をセキュリティ修正版に更新し、配布取り下げとなった `pin-project-lite` を更新

## v0.5.7 (2026-11-25)

### 変更点

- DNG のフィルムシミュレーション取得で XMP の現像プロファイルを優先し、認識できない場合は撮影時の情報を使用
- 日時処理を `chrono` から `jiff` に移行し、既存のリネーム規則と JSON の日時形式を維持
- ExifTool 本体を常駐プロセスとして呼び出す構成に切り替え、macOS・Windows 向けの依存グラフから `chrono` を削除
- Tauri CLI 2.12.0 以降の 2.x を使用し、`STATIC_VCRUNTIME` の非推奨警告を解消
- Rust と Playwright の依存関係を更新
- 配布用GitHub ActionsをNode.js 24対応版へ更新し、Node.js 20の非推奨警告を解消
- artifactのZIP展開を標準`unzip`へ切り替え、Action内部の`Buffer()`非推奨警告を解消
- 手動の配布ワークフロー実行でも成果物のダウンロード・集約を検証できるよう変更（リリース公開はタグ実行時のみ）

## v0.5.6 (2026-10-23)

### 変更点

- GUIで使用していない`anyhow`・`serde_json`の直接依存宣言を削除
- Linuxのサポートを終了し、GUI・CLIのサポート対象をmacOS・Windowsに統一
- Linux向けCLIのビルド・配布とExifToolの準備・探索処理を削除
- Tauriを2.12.5、tauri-buildを2.7.4へ更新し、間接依存のメンテナンス停止警告（`unic-*` 5件）を解消
- 配布対象のmacOS・Windowsに限定した依存関係の監査をCIへ追加し、未使用のLinux／BSD向け依存を監査対象から除外（個別のアドバイザリ無視はなし）
- 配布取り下げ（yanked）の間接依存`yoke-derive`を0.8.3から0.8.4へ更新

## v0.5.5 (2026-09-24)

### 変更点

- Lightroom 後処理スクリプト（macOS `.command` / Windows `.bat`）に Content Credentials 削除の設定を追加し、既定で有効（`REMOVE_CONTENT_CREDENTIALS=1`）に変更

## v0.5.4 (2026-09-24)

### 変更点

- JPG/JPEG の C2PA / Content Credentials (JUMBF) を適用時に削除する CLI / GUI オプションを追加
- Rust と Playwright の直接依存を最新の安定版へ更新し、配布用 ExifTool を最新の production release 13.55 へ更新

## v0.5.3 (2026-04-04)

### 変更点

- ファイル名クリーンアップ時に `_` / `-` / スペースが連続・混在した場合でも 1 つの区切り文字へ正規化し、禁止文字除去後の `DC-|-Art` のようなケースでも `DC-Art` へ安定して整形されるよう改善
- 除外文字列の適用順を見直し、より長いサフィックスを先に除去するよう修正して、DxO 系サフィックスが重複・部分一致する場合の取りこぼしを防止
- XMP のフィルムシミュレーション取得を改善し、`crs:CameraProfile` / `crs:CameraProfilesProfileName` を解釈して `REALA ACE` などのカメラプロファイル由来の名称を正しく取得できるよう修正
- Lightroom 後処理スクリプトと README の除外設定例に `-DxO_DeepPRIME XD3` を追加し、DxO PureRAW 6 系の出力名を既定設定で除去しやすく改善

## v0.5.2 (2026-03-02)

### 変更点

- ファイル名の禁止文字（例: `|`）を `_` へ置換する挙動を廃止し、禁止文字そのものを削除するよう修正
- 禁止文字削除後にファイル名クリーンアップを適用し、`DC-|-Art` が `DC-Art` になるよう整形を改善
- XMP のフィルムシミュレーション取得を改善し、`crs:LookName` / `crs:Look` 内 `crs:Name` を優先して参照するよう変更
- フィルムシミュレーション値の正規化を追加し、`Camera ` プレフィックス付き値を実際の名称へ整形
- 上記挙動を検証する unit test を追加

## v0.5.1 (2026-02-16)

### 変更点

- macOS 向け CLI を `aarch64` / `x86_64` から生成した universal binary へ変更し、Intel Mac / Apple Silicon の両方で実行可能に改善
- Linux / macOS の CLI 配布形式を生バイナリから `tar.gz` に変更し、ダウンロード時の実行権限欠落を防止
- Release 作成ワークフローの CLI asset 名を更新（`fphoto-renamer-cli-linux-x86_64.tar.gz` / `fphoto-renamer-cli-macos-universal.tar.gz` / `fphoto-renamer-cli-windows-x86_64.exe`）
- README に Release Assets の CLI 実行手順と、旧配布形式の暫定対処（`chmod +x`）を追記

## v0.5.0 (2026-02-16)

### 変更点

- CLI の `rename --jpg-input` を複数指定できるようにし、異なるフォルダにある複数JPG/JPEGファイルも一括リネーム可能に変更
- 複数ファイル指定時は1つのリネーム計画として衝突解決（連番サフィックス）を行うよう core を拡張
- 複数ファイル指定かつ `--raw-parent-if-missing` 有効時に、各JPGファイルごとに `JPG親フォルダの1つ上` を RAW 探索ルートとして解決するよう改善
- Lightroom 後処理スクリプト（`.bat` / `.command`）を複数入力パスの受け渡しに対応
- README に複数ファイル入力の実行例を追加

## v0.4.1 (2026-02-16)

### 変更点

- GitHub Release の `v0.4.0` で発生した immutable release 競合に伴い、リリースタグを `v0.4.1` に更新
- アプリ本体の機能変更はなし

## v0.4.0 (2026-02-16)

### 変更点

- CLI の `rename --jpg-input` が、フォルダに加えて単一JPG/JPEGファイル入力にも対応
- 単一ファイル指定時はその1枚のみをリネーム対象にし、非JPGファイルは明示エラーで拒否
- 単一ファイル指定時も `--raw-parent-if-missing` が利用でき、対象JPGの親フォルダの1つ上を RAW 探索ルートとして解決
- Lightroom 後処理スクリプト（`.bat` / `.command`）が、受け取ったファイル/フォルダのパスをそのまま CLI へ渡すよう更新
- README に単一JPG/JPEGファイル入力の実行例を追記

## v0.3.1 (2026-02-11)

### 変更点

- CLI で ExifTool の実行パス自動検出を追加し、`film_sim` 取得の安定性を改善
- Lightroom 後処理スクリプトで、リネーム完了後に JPG フォルダを Finder で開くよう修正

## v0.3.0 (2026-02-11)

### 変更点

- CLI に `--version` / `-V` オプションを追加
- README に macOS の `com.apple.quarantine` 属性による起動ブロック時の対処方法を追記
- タグ push 時に GUI/CLI の成果物を GitHub Release assets として自動添付する CI を追加
- アプリのバージョン表記を `0.3.0` に更新

## v0.2.0 (2026-02-11)

JPG 写真のファイル名を、撮影メタデータとテンプレートを使って一括整形・リネームできます。CLI と GUI の両方を提供し、同じコアロジックで動作します。

### 主な機能

- テンプレートベースの一括リネーム
  - 例: `{year}{month}{day}_{hour}{minute}{second}_{camera_model}_{orig_name}`
- メタデータ参照の優先順位
  - `XMP -> RAW EXIF -> JPG EXIF`
  - 欠損項目は上記順で補完
- RAW 探索ロジック
  - RAW フォルダ指定時: 同名ベースで `XMP -> DNG -> RAF` の順に探索
  - RAW フォルダ未指定時: JPG 親フォルダを RAW 探索ルートにできるオプションを提供
- 文字列整形と安全化
  - 削除文字列（大文字小文字非区別、区切り揺れ吸収）に対応
  - スペースのアンダースコア正規化
  - Windows/macOS 禁止文字の正規化
- 安全な実行フロー
  - 既定は dry-run（プレビューのみ）
  - 明示的な適用（`--apply` / GUI の適用操作）で実リネーム
  - 直近 1 回の undo に対応
- GUI 機能
  - フォルダ選択、ドラッグ＆ドロップ、クリア操作
  - テンプレートトークン挿入とリアルタイム出力サンプル
  - バックアップオプション（適用時に `JPGフォルダ/backup` へ退避）

### CLI 追加コマンド

- `rename`: リネーム計画の生成・表示（`--apply` 指定で適用）
- `undo`: 直近の適用を取り消し
- `config show`: 現在の設定表示

### 対応環境

- GUI: macOS / Windows
- CLI: Linux / macOS / Windows

### 配布と依存同梱

- 配布用 GUI インストーラ（macOS/Windows）は ExifTool を同梱
- Windows MSI は WebView2 Runtime をオフライン同梱
- ExifTool が利用できない環境では `kamadak-exif` にフォールバック

### 既知の制約

- リネーム対象は JPG（JPEG）ファイル
- undo は直近 1 回のみ対応
- RAW フォルダを明示指定した場合、無効パス時はエラー（JPG 側への自動フォールバックなし）
