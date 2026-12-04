# Namelia v1.0.0

画像・動画・書類・音声にAIが中身を見て名前を付け、自然な言葉で探せる常駐アプリです。推論はすべてPCの中で動きます（LiquidAI LFM3-Omni / d1 + llama.cpp）。

## ダウンロード
- **macOS（Apple Silicon・macOS 15以降）**: `Namelia-macOS.zip`（または `Namelia-macOS-Preview.zip`）を展開し、`Namelia.app` を「アプリケーション」へ移動します。**AIの実行環境（llama.cpp）を同梱したので、Homebrew でのインストールは不要になりました。**
- **Windows 10/11 (x64)**: `Namelia-Windows-x64.zip` を展開して `Namelia.exe` を開きます。GPU なし（CPU と RAM だけ）で動きます。
- `Namelia-macOS-Preview.zip` はアドホック署名の版です。Gatekeeperが起動を止めた場合は、[Appleの案内](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac)を参照してください。

## v1.0.0 の新機能
- **設定からアップデートを確認**: Windows ZIP と macOS プレビュー版に対応。次回の更新から、変更のない同梱ファイルを再利用してダウンロード量を減らせます。
- **写っているもので写真を探しやすく**: 「夕焼けの海」「雪の積もった山」のような日本語で、写真の中身から探せる場面が増えました。検索用の d1 に日本語の画像質問向けの追加学習（LoRA、約12MB）を同梱しています（標準モード・CPU のみでも動作）
- **PDF・Word・PowerPoint・Excel・音声に対応**: 1ページ目と本文から書類の種類と相手先を（例: `2026-11-30_御請求書_株式会社サンプル商事.pdf`）、録音は内容を聞いて（例: `2026-11-30_新製品発売日準備メモ.m4a`）、曲は埋め込みのタイトルで名前を付けます。スキャンしたPDFも読めます
- **フォルダをまとめて整理**: デスクトップなどのフォルダを選ぶと、機械的な名前のファイルと AI の名前案を一覧表示。チェックしたものだけを一括で変更します（初回の画面からすぐ試せます）
- **変更の履歴**: Namelia が変えた名前と形式を一覧で確認し、1クリックで元に戻せます
- **名前の形式を選べる**: `{date}_{name}`・`{name}_{date}`・`{ymd}_{name}`・日付なし・自由な形式、区切り文字（`_` / `-` / 空白）
- **拡張子を変えると形式も変わる、が既定でオンに**: `.heic → .jpg`、`.mov → .mp4` など。元のファイルはバックアップし、失敗したら元の形式に戻します（新規インストールのみ。既存の設定はそのまま）
- **書き換えてはいけないファイルは対象外**: JSON・JSONL・CSV・YAML・設定ファイル・コードなどは名前を変えません
- macOS は FFmpeg なしでも動画・録音の音声を解析できるようになりました（Core Audio）

## 廃止した機能

- **macOS の Spotlight 連携**: アドホック署名での配布を続けるため、Spotlight の「Nameliaで検索」アクションを廃止しました。メニューバーの「検索…」から自然文検索を使えます。

## 必要なもの
- 初回利用時にモデルを Hugging Face から取得します。既定では、命名の LFM2.5-VL-450M が約 330 MB、検索の d1-omni-600M が約 670 MB、意味検索の multilingual-e5-small が約 130 MB（合計 約 1.1 GB）です。設定の「モデル」で命名を LFM3-Omni-2B（約 1.4 GB）、検索を d1-2B（約 1.3 GB）に切り替えると、そのモデルを追加で取得します。以降はオフラインで動きます。モデルのライセンス: LiquidAI のモデルは LFM Open License v1.0、multilingual-e5-small は MIT
- FFmpeg は任意です（WebM など一部の形式の解析と動画の形式変換が増えます）
