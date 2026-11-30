# Namelia

[English](README.en.md) | 日本語

macOS / Windows で常駐する、**完全ローカル** な画像・動画・書類・音声の自動命名＆自然文検索アプリです。
エンジンは Rust です。画面は macOS では Swift（メニューバー・設定・検索・Finder 連携・Spotlight）、Windows では Rust の egui（タスクトレイ・設定・検索・エクスプローラー連携）で書かれています。
命名には LiquidAI の生成モデル **LFM3-Omni-2B**（既定）または **LFM2.5-VL-450M**（軽量）を使い、写真や動画のフレームから短い名前を作ります。Omniで動画を解析するときは音声も使います。PDF・Word・PowerPoint・Excel・音声ファイルにも名前を付けられます。検索には **d1-2B**（既定）または **d1-omni-600M**（軽量）を使います。

## macOS（Apple Silicon・macOS 15以降）

`Namelia-macOS.zip` を展開して `Namelia.app` を「アプリケーション」へ移すだけです。追加のインストールは要りません。

- llama.cpp の `llama-server`（Metal 版）を `Namelia.app/Contents/MacOS/llama/` に同梱しています
- OCR は macOS Vision（日本語＋英語）、動画のフレームは AVFoundation、音声は Core Audio（`afconvert`）、サムネイル／画像変換は `sips`。すべて標準搭載です
- `ffmpeg` は任意です。入れると、WebM など Core Audio / AVFoundation が読めない形式の解析と動画の形式変換が増えます（`brew install ffmpeg`）
- 命名用・検索用モデルはそれぞれ初回利用時に Hugging Face から取得します。ダウンロード後はオフラインで使えます

## Windows

Windows 10/11（x64）で `Namelia-Windows-x64.zip` を展開し、`Namelia.exe` を開きます。
同梱の推論エンジンに必要な Visual C++ ランタイム（x64）が見つからない場合、初回起動時にダウンロードするか確認します。同意すると [Microsoftからの公式ダウンロード](https://aka.ms/vc14/vc_redist.x64.exe) が開きます。ダウンロード後、インストーラーを実行してください。

- llama.cpp の CPU ビルドを同梱しています。GPU は使わず **RAM だけ** で動きます（d1-2B 使用中は約 2 GB）。4 GB VRAM の機械でもそのまま使えます。GPU を使う場合は、設定の「モデル」で対応する CUDA / Vulkan 版の `llama-server.exe` の絶対パスを指定し、GPU を有効にします。
- OCR は Windows.Media.Ocr、動画のフレームは Windows の Media Foundation を使います。FFmpeg を入れると、Omniによる動画の音声解析と動画の形式変換も使えます。
- 初回起動時に、エクスプローラーの右クリック（「Nameliaで名前を付ける…」「Nameliaで元の名前に戻す」）と `namelia://` を登録します（HKCU のみで、管理者権限は不要です）。
- Ctrl + Alt + N で検索画面を開きます（Spotlight の代わり）。
- 監視フォルダの既定値は、デスクトップ、ダウンロード、ピクチャ\Screenshots、ビデオ\Screen Recordings です。
- `namelia-cli.exe` はコマンドライン版です。NTFS は大文字小文字を区別しないため、`Namelia.exe` と名前を分けています。

## 開発

```bash
cargo test --features gui                       # 単体テスト
cargo run --features gui --bin namelia-gui      # Windows 版の画面を macOS で動かす（開発用）
brew install mingw-w64                          # Windows 向けクロスビルドの準備
scripts/package-windows.sh                      # dist/Namelia-Windows-x64.zip
scripts/package-macos.sh --preview              # dist/Namelia-macOS-Preview.zip
```

タグ `v*` を push すると、`.github/workflows/release.yml` が Windows（MSVC）と macOS でテストとビルドを行い、Windows版とMacプレビュー版のZIPを下書きリリースに添付します。一般向けのMac版は下記の手順で作成します。

開発中は環境変数 `NAMELIA_HOME` で設定と DB を別のフォルダに分けてください。分けないと、実際に使っている設定のまま監視が始まります。

## macOS でのビルドとインストール

```bash
scripts/build-app.sh --install   # Namelia.app をビルドして /Applications に入れる（Xcode が必要）
open /Applications/Namelia.app
```

`app/Namelia.xcodeproj` を Xcode で開いてビルドすることもできます。ビルド中に Rust エンジンが自動でビルドされ、`Contents/MacOS/namelia-engine` に組み込まれます。

### Mac版の配布ZIP

一般配布用の `Namelia-macOS.zip` を作るには、Macに Developer ID Application 証明書と、事前に作成した [notarytoolのキーチェーンプロファイル](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow) が必要です。

```bash
NAMELIA_DEVELOPER_ID='Developer ID Application: …' \
NAMELIA_NOTARY_PROFILE='namelia-notary' \
scripts/package-macos.sh --release
```

このコマンドは同梱のRustエンジンとアプリに署名し、Appleの公証チケットをアプリに添付してから `dist/Namelia-macOS.zip` を作ります。ダウンロードしたら展開し、アプリを「アプリケーション」へ移動します。開発用の `Namelia-macOS-Preview.zip` はアドホック署名のため、Gatekeeperが起動を止める場合があります。


## アプリの使い方

| どこから | できること |
|---|---|
| Dock / Finder からアプリを開く | 使い方の案内、ファイルを選んで名前を付け直す、検索、設定 |
| メニューバーのアイコン | 状態の表示、検索、ファイルの名前を付け直す、フォルダをまとめて整理、変更の履歴、直前の変更を元に戻す、一時停止、使い方、設定、終了 |
| フォルダをまとめて整理 | フォルダ内の機械的な名前のファイルと AI の名前案を一覧表示し、チェックしたものだけを一括で変更（まだ何も変えずに試せます） |
| 変更の履歴 | Namelia が変えた名前・形式の一覧。1 クリックで元に戻す、Finder で表示 |
| 設定ウィンドウ | 監視フォルダ、自動命名、名前の言語・形式（`{date}_{name}` などのテンプレートと区切り文字）、命名モデル・検索モデル、形式変換（既定オン・元ファイルはバックアップ）、検索、学習データ、ログイン時に起動 |
| Finder で右クリック | 「Nameliaで名前を付ける…」（AI の候補から選ぶか自分で入力）、「Nameliaで元の名前に戻す」 |
| Spotlight | 「Nameliaで検索」アクションを選び、検索内容を入力 |
| ショートカット.app / Siri | 「Nameliaで検索」「Nameliaで名前を付ける」 |
| URL | `namelia://search?q=海の写真`、`namelia://rename?path=/path/to/file`、`namelia://settings`（Raycast・Alfred のキーワード登録に使えます） |

検索画面では、フォルダ（サブフォルダを含む）と種類（画像・動画・書類・音声）で絞り込めます。結果は関連度順と名前順（昇順・降順）を切り替えられます。

Finder の右クリックに出ない場合は、システム設定 → キーボード → キーボードショートカット → サービス → 「ファイルとフォルダ」で Namelia の項目をオンにしてください。

## コマンドライン

設定画面の「ターミナル用コマンドをインストール」で `~/.local/bin/namelia` が作られます。

| コマンド | 内容 |
|---|---|
| `namelia name FILE… [--apply] [-v]` | 命名案の表示（`--apply` で変更、`-v` で判定の詳細） |
| `namelia rename FILE --to NAME` | 指定した名前に変更（履歴に残り、元に戻せます） |
| `namelia search "スターバックスのレシート" [--folder DIR] [--media image\|video\|document\|audio] [--open N]` | 自然文検索（日英） |
| `namelia scan DIR [--all] [--json]` | 名前を付け直せるファイルの一覧（一括ドライラン用。`--all` で人が付けた名前も含める） |
| `namelia restore FILE…` / `--last N` / `--id ID` | 元のファイル名（変換時は元のデータ）に復元。`--id` は履歴の 1 件とその後の変更を戻す |
| `namelia history [-n N] [--json]` | 変更履歴 |
| `namelia convert FILE EXT` | 手動変換（元ファイルはバックアップへ） |
| `namelia mode standard\|advanced` | d1-omni-600M ⇄ d1-2B |
| `namelia config show\|set KEY VALUE` | 設定（`~/Library/Application Support/Namelia/config.toml`） |
| `namelia sft stats\|export OUT.jsonl` | 教師データの確認・書き出し |
| `namelia ctl status\|pause\|resume` | 常駐エンジンの操作 |

## 仕組み

1. **画像・動画・書類・音声**：写真は画像そのもの、動画は代表フレームと終盤のフレームを命名に使います。OCRの文字や、Omniで取得できた音声は補足として渡します。PDF は 1 ページ目の画像と文字、Word・PowerPoint・Excel は本文、音声は埋め込みのタイトルか（なければ）録音の内容を使います。JSON・JSONL・CSV・設定ファイル・コードなど、名前が変わると困るファイルは対象外です。
2. **命名**：命名モデルが短いタイトルを生成します。特定できた会話画面や製品のタイトルカードには専用ルールも使います。
3. **手動確認**：生成できなかった場合は、d1の判定やOCRに基づく参考候補を表示します。そのファイルの自動命名は保留します。
4. **検索**：検索のたびに推論します。要約・埋め込みは一切保存しません。
   1. ファイル名と OCR 文字列で語彙的に絞り込みます（日本語は bi-gram）。
   2. 全候補を対象に choice を正順と逆順で 1 回ずつ実行し、順序による偏りを打ち消します。
   3. ファイルごとに yes/no を判定します。
   4. 2 と 3 を合わせて最終スコアにします。
5. **重複回避**：
   - 名前の衝突時は `_2` などを付けます。上書きは `renamex_np(RENAME_EXCL)` により起こりません。
   - 中身が同一（blake3 ハッシュ一致）のファイルには、以前の判定を再利用します（推論 0 秒）。
6. **形式変換の保護**：
   1. 元データを APFS clonefile でバックアップします（`backups/`、30 日保持）。
   2. 隠しの一時ファイルに変換します。
   3. マジックバイト・デコード可否・再生時間を検証します。
   4. 問題がなければアトミックに置き換えます。
   5. 失敗時は一時ファイルを削除し、中身に合った拡張子へ戻して通知します。
7. **識別**：(dev, inode, birthtime) でファイルを追跡するため、リネームや移動のあとも元の名前に戻せます。

## 初期版の実測（M 系 Mac、合成テスト画像 10 枚）

| | 標準 d1-omni-600M (Q8_0) | Advanced d1-2B (Q4_K_M) |
|---|---|---|
| 命名の速さ（ロード後） | 画像 0.2〜0.4 秒、動画 0.6〜0.8 秒 | 画像 0.5〜0.8 秒、動画 1.6 秒 |
| 検索の速さ（ロード後） | 0.3〜0.5 秒 | 0.6〜1.2 秒 |
| ロード中のメモリ（llama-server） | 約 0.8〜0.9 GB | 約 1.7 GB |
| 命名 | 文字を含む画像 7/7 で主題を正しく選択 | 同じ。料理の写真を「料理」と判定できる |
| 検索（1 位正解） | 9/10 | 7/9（重みと質問文を 600M で調整したため未最適化） |

- 待機中のメモリはエンジン 15 MB とアプリだけです。モデルは 90 秒使わないと自動で解放されます。
- 「スタバ」のような略称は、どちらのモデルも学習していません。

## 教師あり学習（SFT）

ユーザーの修正操作が、自動的にローカルの教師データとして記録されます。

- 自動で付けた名前をユーザーが変更した → 正解の名前
- 元に戻された → 不正解だった候補
- 検索結果を開いた → 関連あり

`namelia sft export` で d1 の質問形式（state / questions / answers）の JSONL として書き出せます。**学習そのものは自動では実行しません。**
会話全体を表す名前の手直しは、命名候補の選択例として記録されます。


## ライセンス

Namelia本体は [MIT License](LICENSE) です。同梱ライブラリとモデルは [第三者ライセンス](packaging/THIRD_PARTY_NOTICES.txt) を参照してください。
