Namelia for Windows
===================

画像・動画にAIで名前を付け、自然な言葉で検索できるアプリです。すべてこのPCの中で動きます。

はじめかた
1. このフォルダを好きな場所（例: ドキュメント\Namelia）に置き、Namelia.exe を開きます。
2. Microsoft Visual C++ ランタイム（x64）が見つからない場合、ダウンロードするか確認します。
   「ダウンロード」を選ぶとMicrosoftの公式ダウンロードが開きます。取得したインストーラーを実行してください。
3. 最初の命名・検索で、選択したモデルをダウンロードします。
   設定の「命名モデル」で LFM2.5-VL-450M（軽量）を選ぶと、同梱のOCR補助LoRAを日本語の画像命名で利用します。
4. 画面右下の通知領域に Namelia のアイコンが出ます。ウィンドウを閉じても動き続けます。

できること
- デスクトップ・ダウンロード・スクリーンショットのフォルダに増えた「Screenshot ...」「IMG_1234」などに自動で名前を付けます。
- 画像・動画を右クリック →「Nameliaで名前を付ける…」で、AIの候補から名前を選べます。
  （Windows 11 では「その他のオプションを確認」の中にあります）
- Ctrl + Alt + N で検索画面を開きます。namelia://search?q=海の写真 でも呼び出せます。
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
- llama.cpp (MIT License) — llama フォルダ
- AI モデル LiquidAI d1 (LFM Open License v1.0) は初回起動時に Hugging Face から取得されます。
- 450M用の学習済みOCR補助LoRA — namelia-450m-ocr-role-lora.gguf、LFM-OPEN-LICENSE.txt
