Namelia for Windows
===================

画像・動画にAIで名前を付け、自然な言葉で検索できるアプリです。すべてこのPCの中で動きます。

はじめかた
1. 「Namelia-Windows-x64」フォルダを名前を変えず好きな場所（例: ドキュメント\Namelia-Windows-x64）に置き、Namelia.exe を開きます。
2. 初めてホームを開いたときに、検索モデルをd1-2B（精度重視）かd1-omni-600M（速度・省メモリ重視）から選びます。あとから設定で変更できます。
   最初の命名・検索で、必要なモデルをダウンロードします。既定の命名モデルLFM2.5-VL-450Mは、日本語の画像命名で同梱のOCR補助LoRAを利用します。
3. 画面右下の通知領域に Namelia のアイコンが出ます。ウィンドウを閉じても動き続けます。

できること
- デスクトップ・ダウンロード・スクリーンショットのフォルダに増えた「Screenshot ...」「IMG_1234」などに自動で名前を付けます。
- 画像・動画を右クリック →「Nameliaで名前を付ける…」で、AIの候補から名前を選べます。
  （Windows 11 では「その他のオプションを確認」の中にあります）
- 検索・設定・変更の履歴は、それぞれ別のウィンドウで開きます。ホームの下部や通知領域のメニューから開けます。
- Ctrl + Alt + N で検索ウィンドウを開きます。namelia://search?q=海の写真 でも呼び出せます。
- 監視対象のファイルで拡張子だけを変更すると、対応形式なら中身も変換します（既定オン、元ファイルはバックアップ）。
- 間違えたら「元の名前に戻す」でいつでも戻せます。

動作環境
- Windows 10 / 11（64bit）
- メモリ 8 GB 以上を推奨。GPU は使わず CPU と RAM だけで動きます（モデル使用中は約2 GB）。
  GPUを使う場合は、別途用意したCUDA / Vulkan版の llama-server.exe を設定で指定してください。
- 日本語の文字認識には Windows の日本語言語パック（OCR）が必要です（日本語版 Windows には入っています）。
- FFmpegを入れると、Omniが動画の音声も参照し、動画の形式変換もできます（winget install ffmpeg）。

アンインストール
1. 通知領域のアイコンから Namelia を終了します。
2. このフォルダで「namelia-cli.exe uninstall」を実行すると、右クリックメニューとサインイン時の起動を削除します。
3. フォルダと %APPDATA%\Namelia を削除します。

ライセンスと同梱ソフトウェア
- Namelia (MIT License) — LICENSE.txt
- llama.cpp (MIT License) — llama フォルダ。検索を速くするパッチを当ててソースからビルドしたもの（パッチは Namelia のソースの packaging/llama.cpp）
- BoringSSL — llama\LICENSE-BoringSSL.txt、mingw-w64 ランタイム — LICENSE-mingw-w64.txt、LICENSE-winpthreads.txt
- AI モデル LiquidAI d1 (LFM Open License v1.0) は初回起動時に Hugging Face から取得されます。
- 450M用の学習済みOCR補助LoRA — namelia-450m-ocr-role-lora.gguf、LFM-OPEN-LICENSE.txt
- d1-omni 600M用の日本語画像検索LoRA — namelia-d1-ja-visual-lora.gguf、LFM-OPEN-LICENSE.txt（学習データは THIRD_PARTY_NOTICES.txt）
