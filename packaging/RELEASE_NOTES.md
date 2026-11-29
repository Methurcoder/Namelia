# Namelia v0.2.0

画像・動画にAIで名前を付け、自然な言葉で検索できる常駐アプリ。推論はすべてPCの中で動きます（LiquidAI d1 + llama.cpp）。

## ダウンロード
- **Windows 10/11 (x64)**: `Namelia-Windows-x64.zip` — 展開して `Namelia.exe` を開くだけ。GPU 不要（CPU と RAM で動作）。
- **macOS (Apple Silicon)**: `Namelia-macOS.zip` — `Namelia.app` を「アプリケーション」へ。`brew install llama.cpp` が必要です。
  署名していないため、初回は右クリック →「開く」で起動してください。

## 主な機能
- スクリーンショット・写真・画面収録に自動で名前（例: `2026-11-29_ご請求書.png`、`2026-11-03_OpenAI_DevDay_2026_Sam_Altman.mov`）
- 右クリック「Nameliaで名前を付ける…」で AI の候補から選択、「元の名前に戻す」でいつでも復元
- 自然文検索（日本語 / English）— Spotlight（macOS）、Ctrl+Alt+N（Windows）、`namelia://search?q=…`
- 拡張子を変えると中身の形式も変換（設定でオン、失敗時は元に戻して保護）
- 修正内容をローカルの学習データとして記録（SFT 用に書き出し可能）

## このリリースの変更
- 既定モデルを d1-2B（高精度）に変更。軽量な d1-omni-600M も選べます
- 動画: イベント名を登壇者名より優先（「イベント名_人名」）、フレームをまたいで繰り返し出る文字（ロゴ・透かし）を重視
- 真っ暗な動画は内容を推測せず、自動の名前変更もしない
- 「紹介動画」はタイトルカードがはっきりある時だけ
- Windows 版を追加（タスクトレイ、エクスプローラーの右クリック、RAM のみで動作）

## 必要なもの
- 初回にモデルを Hugging Face から取得します（d1-2B: 約 1.3 GB）。モデルのライセンス: LFM Open License v1.0
