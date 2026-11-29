# Namelia

macOS / Windows で常駐する、**完全ローカル** な画像・動画の自動命名＆自然文検索アプリです。
エンジンは Rust です。画面は macOS では Swift（メニューバー・設定・検索・Finder 連携・Spotlight）、Windows では Rust の egui（タスクトレイ・設定・検索・エクスプローラー連携）で書かれています。
推論は LiquidAI の decision model **d1-2B**（既定・高精度）／ **d1-omni-600M**（軽量）を llama.cpp で実行します。

## 必要なもの

```bash
brew install llama.cpp ffmpeg   # llama.cpp は v1.0.0 以上（/v1/systemone 対応）
```

- OCR は macOS Vision（日本語＋英語、追加インストール不要）
- サムネイル／画像変換は `sips`（標準搭載）、動画のフレーム抽出・変換は `ffmpeg`
- モデルは初回のみ Hugging Face から取得（600M: 約 670 MB、2B: 約 1.3 GB）。以降はネット不要

## Windows

`Namelia-Windows-x64.zip` を展開して `Namelia.exe` を開くだけで使えます（インストーラーなし）。

- llama.cpp の CPU ビルドを同梱しています。GPU は使わず **RAM だけ** で動きます（d1-2B 使用中は約 2 GB）。4 GB VRAM の機械でもそのまま使えます。設定の「モデル」で GPU を使うようにもできます。
- OCR は Windows.Media.Ocr、動画のフレームは Windows の Media Foundation を使います。ffmpeg は動画の形式変換をするときだけ必要です。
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
scripts/package-macos.sh                        # dist/Namelia-macOS.zip
```

タグ `v*` を push すると、`.github/workflows/release.yml` が Windows（MSVC）と macOS でテストとビルドを行い、2つの zip を下書きリリースに添付します。

開発中は環境変数 `NAMELIA_HOME` で設定と DB を別のフォルダに分けてください。分けないと、実際に使っている設定のまま監視が始まります。

## macOS でのビルドとインストール

```bash
scripts/build-app.sh --install   # Namelia.app をビルドして /Applications に入れる（Xcode が必要）
open /Applications/Namelia.app
```

`app/Namelia.xcodeproj` を Xcode で開いてビルドすることもできます。ビルド中に Rust エンジンが自動でビルドされ、`Contents/MacOS/namelia-engine` に組み込まれます。

## アプリの使い方

| どこから | できること |
|---|---|
| Dock / Finder からアプリを開く | 使い方の案内、ファイルを選んで名前を付け直す、検索、設定 |
| メニューバーのアイコン | 状態の表示、検索、ファイルの名前を付け直す、直前の変更を元に戻す、一時停止、使い方、設定、終了 |
| 設定ウィンドウ | 監視フォルダ、自動命名、名前の言語と日付、モデル（高精度 d1-2B / 軽量 d1-omni-600M）、形式変換（既定オフ）、検索、学習データ、ログイン時に起動 |
| Finder で右クリック | 「Nameliaで名前を付ける…」（AI の候補から選ぶか自分で入力）、「Nameliaで元の名前に戻す」 |
| Spotlight | 「Nameliaで検索」アクションを選び、検索内容を入力 |
| ショートカット.app / Siri | 「Nameliaで検索」「Nameliaで名前を付ける」 |
| URL | `namelia://search?q=海の写真`、`namelia://rename?path=/path/to/file`、`namelia://settings`（Raycast・Alfred のキーワード登録に使えます） |

検索画面では、フォルダ（サブフォルダを含む）と画像・動画の種類で絞り込めます。結果は関連度順と名前順（昇順・降順）を切り替えられます。

Finder の右クリックに出ない場合は、システム設定 → キーボード → キーボードショートカット → サービス → 「ファイルとフォルダ」で Namelia の項目をオンにしてください。

## コマンドライン

設定画面の「ターミナル用コマンドをインストール」で `~/.local/bin/namelia` が作られます。

| コマンド | 内容 |
|---|---|
| `namelia name FILE… [--apply] [-v]` | 命名案の表示（`--apply` で変更、`-v` で判定の詳細） |
| `namelia rename FILE --to NAME` | 指定した名前に変更（履歴に残り、元に戻せます） |
| `namelia search "スターバックスのレシート" [--folder DIR] [--media image\|video] [--open N]` | 自然文検索（日英） |
| `namelia restore FILE…` / `--last N` | 元のファイル名（変換時は元のデータ）に復元 |
| `namelia history` | 変更履歴 |
| `namelia convert FILE EXT` | 手動変換（元ファイルはバックアップへ） |
| `namelia mode standard\|advanced` | d1-omni-600M ⇄ d1-2B |
| `namelia config show\|set KEY VALUE` | 設定（`~/Library/Application Support/Namelia/config.toml`） |
| `namelia sft stats\|export OUT.jsonl` | 教師データの確認・書き出し |
| `namelia ctl status\|pause\|resume` | 常駐エンジンの操作 |

## 仕組み

d1 は**文章を生成しない判定モデル**（choice / score / yes-no の確率を返し、出力トークンは 0）です。そのため次の流れで動きます。

1. **OCR**：Vision で文字行を抽出します。動画の命名では冒頭から終盤までサンプリングし、終盤を細かめに探します。画面の変化と文字らしい輪郭を使って選んだ最大 `video_frames` 枚に OCR をかけます。紹介文と製品名・バージョンがタイトルカードに出ていれば、「製品名_紹介動画」のように命名できます。画像で会話ログや吹き出し型の会話画面を検出できた場合は、「ユイとのチャット」「チャット」のような名前を提案します。
2. **重要度判定**：「どの行がタイトル・主題か」をモデルが選択（choice）し、文字の大きさ・位置によるヒューリスティックと 4:6 で統合します。画像のカテゴリ分類（vision）はこれと並列に実行します。
3. **命名候補の判定**：重要な行とカテゴリ（日英ラベル）から候補を作り、モデルが候補を選択（choice）します。動画は代表フレーム1枚をカテゴリ判定に使い、候補の選択には OCR を使います。結果は事前スコアと 3:7 で統合します。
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
