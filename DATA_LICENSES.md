# 学習データとモデルのライセンス

対象は2026年12月4日に行った、日本語画像検索向けの d1-omni-600M の LoRA 学習です。Namelia 本体の [MIT ライセンス](LICENSE) と、以下のデータ・モデルの条件は個別に適用されます。同梱物の条件は [第三者ライセンス](packaging/THIRD_PARTY_NOTICES.txt) に記載しています。

## 同梱する LoRA（namelia-d1-ja-visual-lora.gguf）

アプリに同梱する `packaging/models/namelia-d1-ja-visual-lora.gguf` は、CC BY 4.0 以下の条件のデータだけで Kaggle 上で学習しました。画像はすべて画像単位のライセンスで絞り込み、NC・SA・ND の画像は含みません。後述の「実験」の節にある LoRA とは別物で、そちらのデータは使っていません。

| データ | 条件 | 使い方 |
| --- | --- | --- |
| [MS COCO 2017](https://cocodataset.org) train の注釈（キャプション・物体） | CC BY 4.0 | 画像ライセンスが CC BY 2.0、"No known copyright restrictions"、"United States Government Work" の画像 14,000 枚に限定 |
| [STAIR Captions v1.2](https://github.com/STAIR-Lab-CIT/STAIR-captions) | CC BY 4.0 | 同じ COCO 画像の日本語キャプション |
| [Open Images V7](https://storage.googleapis.com/openimages/web/index.html) validation/test の人手検証済みラベル | 注釈 CC BY 4.0、画像 CC BY 2.0 | CC BY 2.0 の画像 16,000 枚。人手で「写っている／写っていない」と確認されたラベルを使用 |
| [Localized Narratives](https://google.github.io/localized-narratives/) の Open Images validation/test 説明文 | CC BY 4.0 | 上と同じ Open Images 画像のうち 15,085 枚の説明文から検索語を作成（画像は追加していない） |
| [Qwen3-4B-Instruct-2507](https://huggingface.co/Qwen/Qwen3-4B-Instruct-2507)（リビジョン `cdbee75f17c01a7cc42f958dc650907174af0554`） | Apache-2.0 | COCO キャプションと Localized Narratives の説明文から日英の検索語を作成し、クラス名を日本語に翻訳 |
| [LiquidAI d1-omni-600M](https://huggingface.co/LiquidAI/d1-omni-600M/tree/02b55d7076f15129e59ab3f94783f32c4b088674) | LFM Open License v1.0 | 基盤モデル。英語の質問への自身の回答を教師にした |

画像30,000枚の内訳は CC BY 2.0 が 29,671 枚、"No known copyright restrictions" が 329 枚です。画像ごとの出典URL・作者・ライセンス・加工内容（EXIF の向きを適用、448×448 以内に縮小、JPEG 品質90）は [`packaging/models/namelia-d1-ja-visual-lora-sources.csv.gz`](packaging/models/namelia-d1-ja-visual-lora-sources.csv.gz) に記録しています。COCO の画像は COCO のメタデータに作者名がないため、Flickr の URL で出典を示しています。使用した Localized Narratives の説明文（画像・Open Images ID・注釈ファイル・注釈者ID）は [`packaging/models/namelia-d1-ja-visual-lora-narratives.csv.gz`](packaging/models/namelia-d1-ja-visual-lora-narratives.csv.gz) に記録しています。

**評価データの除外。** Namelia の評価画像31枚と検索30問は学習に使っていません。評価画像の 64 ビット dHash（左右反転を含む）だけを学習用の Kaggle ノートブックに渡し、ハミング距離10以下の学習候補画像57枚を除外しました。評価画像の画素と評価の質問文はアップロードしていません。チェックポイントと検索の採用しきい値は、学習データから分けた700枚の検証画像で選びました。

出典: Tsung-Yi Lin ほか『Microsoft COCO: Common Objects in Context』（ECCV 2014）、Yuya Yoshikawa ほか『STAIR Captions: Constructing a Large-Scale Japanese Image Caption Dataset』（ACL 2017）、Kuznetsova ほか『The Open Images Dataset V4』（IJCV 2020）、Jordi Pont-Tuset ほか『Connecting Vision and Language with Localized Narratives』（ECCV 2020）。

## 実験: MS COCO 2017

COCO Consortium の物体検出注釈は [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) です。実験では注釈にある物体クラス、領域の大きさ、画像IDから学習・検証用の組を選び、クラス名を日本語にして二択の質問を作りました。元画像の著作権は撮影者などの権利者にあります。画像ごとの利用条件と、COCO が案内している Flickr の条件を確認する必要があります。[COCO 利用条件](https://cocodataset.org/dataset/termsofuse.htm) · [Flickr 利用条件](https://www.flickr.com/help/terms)

画像と注釈の入力には `detection-datasets/coco` の検証シャード `val-00000-of-00002-c4f2e391ee4aba11.parquet` を使用しました。元の `instances_val2017.json` に保存された画像IDとライセンス番号を照合し、初回学習に使った530枚を集計しました。これは注釈に記録されたライセンスの集計で、各作品の権利者表示を個別に再確認した件数ではありません。[入力シャード](https://huggingface.co/datasets/detection-datasets/coco/blob/main/data/val-00000-of-00002-c4f2e391ee4aba11.parquet) · [照合に使用した元注釈のミラー](https://huggingface.co/datasets/srishti-kaushik/COCO-2017/blob/3e3628d52b78d7e18860087b297efeb282b5a6a1/raw/annotations/instances_val2017.json)

| 画像ライセンス | 学習 | 検証 |
| --- | ---: | ---: |
| CC BY 2.0 | 97 | 29 |
| CC BY-SA 2.0 | 37 | 14 |
| CC BY-ND 2.0 | 26 | 5 |
| CC BY-NC 2.0 | 74 | 23 |
| CC BY-NC-SA 2.0 | 157 | 51 |
| CC BY-NC-ND 2.0 | 139 | 58 |
| 合計 | 530 | 180 |

学習画像のうち370枚に非商用条件、165枚に改変禁止条件があります。139枚は両方の条件に該当します。この混在セットを使った LoRA と結合済み GGUF はローカルの実験用として扱います。

### NC・SA・ND を除いた再学習

元注釈の画像ライセンスが CC BY 2.0 の行だけを先に選び、その中から学習235枚（912組）と検証33枚（138組）を作成しました。初回学習に使った画像のうち、NC・SA・ND のいずれかに該当する433枚は、新しい学習・検証セットから除外しました。Places365 も除外し、LoRA は Liquid AI の公開基盤モデルから作り直しました。画像IDと元画像URL、ライセンス、画像への変更内容はローカルの画像台帳に記録しています。写真ごとの権利者表示の照合は公開配布前に残っています。[CC BY 2.0](https://creativecommons.org/licenses/by/2.0/)

出典は Tsung-Yi Lin ほか『Microsoft COCO: Common Objects in Context』（ECCV 2014）です。[原論文](https://arxiv.org/abs/1405.0312)

## 実験: Places365-Standard

追加実験には MIT CSAIL 配布の `val_256.tar` と `filelist_places365-standard.tar` を使用しました。公式の風景クラスを日本語の二択質問に変換し、画像が重複しないように学習336枚・検証172枚に分けました。公式リポジトリは画像の著作権が各権利者に帰属すると記載しています。リポジトリのソフトウェアには MIT、公式の学習済み Places-CNN には CC BY の案内があります。今回使用した画像一式の商用学習と再配布に必要な権利は確認できていません。追加学習の重みはローカルの実験用として扱います。[公式リポジトリの権利表示](https://github.com/CSAILVision/places365#acknowledgements) · [公式画像配布](https://data.csail.mit.edu/places/places365/val_256.tar) · [資料で参照されている旧配布条件](https://web.archive.org/web/20210220220343/http://places2.csail.mit.edu/download.html)

出典は Bolei Zhou、Agata Lapedriza、Aditya Khosla、Aude Oliva、Antonio Torralba『Places: A 10 Million Image Database for Scene Recognition』（IEEE TPAMI）です。[論文](https://doi.org/10.1109/TPAMI.2017.2723009)

## 基盤モデルと評価データ

- **Liquid AI d1-omni-600M**。固定リビジョン `02b55d7076f15129e59ab3f94783f32c4b088674` を使用しました。Liquid AI の LFM License v1.0 第4節は再配布時のライセンス文の同梱、変更箇所の通知、既存の権利・帰属表示の保持などを定めています。第5節には商用利用の年間売上基準（1,000万米ドル）が記載されています。製品向けのモデルを配布する場合は、使用したデータの条件と基盤モデルの第4・5節を確認してください。[固定リビジョンのライセンス](https://huggingface.co/LiquidAI/d1-omni-600M/blob/02b55d7076f15129e59ab3f94783f32c4b088674/LICENSE)
- **Helsinki-NLP opus-mt-ja-en**。固定リビジョン `0770961a39ba6bd66305b149c3f4110bcafca2e6` を日英翻訳による比較測定に使用しました。モデルカードの表示は Apache-2.0 です。翻訳モデルは LoRA 学習に使用していません。[モデルカード](https://huggingface.co/Helsinki-NLP/opus-mt-ja-en/tree/0770961a39ba6bd66305b149c3f4110bcafca2e6)
- **Namelia の評価30問と画像31枚**。ローカル評価で使用しました。画像と質問は学習用の入力から除外しました。画像・評価素材に対して、この文書は新たな利用許諾を付与しません。

公開配布向けに再学習する場合は、利用条件が明確な画像を選び、画像ID・出典・権利者・ライセンス・変更内容を台帳に保存します。その台帳で確認した画像から学習をやり直すことで、配布する重みの由来を追跡できます。
