# Namelia

macOS 常駐の **完全ローカル** な画像・動画の自動命名＆自然文検索アプリ（Rust）。
推論は LiquidAI の decision model **d1-omni-600M**（標準）／ **d1-2B**（Advanced）を llama.cpp で実行します。

## 必要なもの

```bash
brew install llama.cpp ffmpeg   # llama.cpp は v1.0.0 以上（/v1/systemone 対応）
```

- OCR は macOS Vision（日本語＋英語、追加インストール不要）
- サムネイル／画像変換は `sips`（標準搭載）、動画のフレーム抽出・変換は `ffmpeg`
- モデルは初回のみ Hugging Face から取得（600M: 約 670 MB）。以降はネット不要

```bash
cargo build --release
./target/release/namelia setup      # 依存チェック＋モデル取得・起動確認
./target/release/namelia install    # ログイン時に自動起動（メニューバー「名」）
```

## 使い方

| コマンド | 内容 |
|---|---|
| `namelia app` | メニューバー常駐（監視・検索ダイアログ・元に戻す・各種切替） |
| `namelia daemon` | UI なし常駐 |
| `namelia name FILE… [--apply] [-v]` | 命名案の表示（`--apply` で変更、`-v` で判定の詳細） |
| `namelia search "スタバのレシート" [--open N]` | 自然文検索（日英） |
| `namelia restore FILE…` / `--last N` | 元のファイル名（変換時は元のデータ）に復元 |
| `namelia history` | 変更履歴 |
| `namelia convert FILE EXT` | 手動変換（元ファイルはバックアップへ） |
| `namelia mode standard\|advanced` | d1-omni-600M ⇄ d1-2B |
| `namelia config show\|set KEY VALUE` | 設定（`~/Library/Application Support/namelia/config.toml`） |
| `namelia sft stats\|export OUT.jsonl` | 教師データの確認・書き出し |

主な設定項目：

- `watch_dirs`：監視するフォルダ（既定は `~/Desktop` と `~/Downloads`）
- `rename_only_generic_names`：既定 true。`Screenshot…`／`IMG_1234`／`スクリーンショット…` のような機械的な名前のファイルだけを自動で変更
- `convert_on_extension_change`：既定 **false**。true にすると、拡張子だけ変えたときに中身の形式も変換
- `mode`：standard（d1-omni-600M）または advanced（d1-2B）
- `model.advanced.hf`：Advanced で使うモデル（既定 `LiquidAI/d1-2B-GGUF:Q4_K_M`）
- `model.*.gguf` / `model.*.mmproj`：ローカルの GGUF ファイル（SFT 済みモデルの差し替えに使用）
- `model.idle_unload_secs`：無操作がこの秒数続くとモデルを解放
- `search_use_images`：検索時に画像も参照するか
- `store_ocr_text`：OCR の文字列を DB に保存するか

## 仕組み

d1 は**文章を生成しない判定モデル**（choice / score / yes-no の確率を返し、出力トークンは 0）です。そのため次の流れで動きます。

1. **OCR**：Vision で文字行を抽出します。動画は `video_frames` 枚のフレームを均等に抜き出して解析します。
2. **重要度判定**：「どの行がタイトル・主題か」をモデルが選択（choice）し、文字の大きさ・位置によるヒューリスティックと 4:6 で統合します。画像のカテゴリ分類（vision）はこれと並列に実行します。
3. **命名候補の判定**：重要な行とカテゴリ（日英ラベル）から候補を作り、画像を見せたうえでモデルが選択（choice）します。結果は事前スコアと 3:7 で統合します。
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

## 実測（M 系 Mac、d1-omni-600M Q8_0）

- 命名：画像 0.2〜0.35 秒/枚、動画 0.6 秒/本（モデルのロード後）
- 検索：10 ファイルで 0.5 秒（ロード後）
- メモリ：常駐プロセス 15 MB（メニューバー版は 76 MB）、モデルのロード中は llama-server が +830 MB。90 秒操作がないと自動で解放
- 合成テストでの精度：
  - 命名：文字を含む画像 7/7 で正しい主題を選択
  - 検索：top-1 で 7/8（「スタバ」のような略称は未学習）

## 教師あり学習（SFT）

ユーザーの修正操作が、自動的にローカルの教師データとして記録されます。

- 自動で付けた名前をユーザーが変更した → 正解の名前
- 元に戻された → 不正解だった候補
- 検索結果を開いた → 関連あり

`namelia sft export` で d1 の質問形式（state / questions / answers）の JSONL として書き出せます。**学習そのものは自動では実行しません。**
