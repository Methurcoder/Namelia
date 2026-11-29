# Namelia v0.1.0

画像・動画にAIで名前を付け、自然な言葉で検索できる常駐アプリ。推論はすべてPCの中で動きます（LiquidAI LFM3-Omni / d1 + llama.cpp）。

## ダウンロード
- **Windows 10/11 (x64)**: `Namelia-Windows-x64.zip` — 展開して `Namelia.exe` を開きます。Visual C++ ランタイム（x64）が見つからなければ、Microsoftからダウンロードするか確認します。AI推論は初期状態でCPUを使います。
- **macOS（Apple Silicon・macOS 15以降）**: 公証済みの `Namelia-macOS.zip` が添付されている場合は、展開して `Namelia.app` を「アプリケーション」へ移動します。先に `brew install llama.cpp ffmpeg` を実行してください。
- `Namelia-macOS-Preview.zip` はアドホック署名の開発版です。Gatekeeperが起動を止めた場合は、[Appleの案内](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac)を参照してください。

## 主な機能
- スクリーンショット・写真・画面収録に自動で名前（例: `2026-11-29_ご請求書.png`、`2026-11-03_OpenAI_DevDay_2026_Sam_Altman.mov`）
- 右クリック「Nameliaで名前を付ける…」で AI の候補から選択、「元の名前に戻す」でいつでも復元
- 自然文検索（日本語 / English）— Spotlight（macOS）、Ctrl+Alt+N（Windows）、`namelia://search?q=…`
- 拡張子を変えると中身の形式も変換（設定でオン、失敗時は元に戻して保護）
- 修正内容をローカルの学習データとして記録（SFT 用に書き出し可能）

## はじめての公開版のポイント
- 命名は LFM3-Omni-2B、検索は d1-2B。どちらも軽量なモデルに切り替えられます
- 動画: イベント名を登壇者名より優先（「イベント名_人名」）、フレームをまたいで繰り返し出る文字（ロゴ・透かし）を重視
- 真っ暗な動画は内容を推測せず、自動の名前変更もしない
- 「紹介動画」はタイトルカードがはっきりある時だけ
- Windows 版はタスクトレイ・エクスプローラーの右クリックに対応し、GPU なし（RAM のみ）で動作

## 必要なもの
- 初回利用時にモデルを Hugging Face から取得します（命名の LFM3-Omni-2B は約 1.4 GB、検索の d1-2B は約 1.3 GB）。モデルのライセンス: LFM Open License v1.0
