// Every piece of text in the film, per language. The Namelia app UI itself is Japanese-only today, so its
// labels stay Japanese in both versions; captions, macOS chrome and the generated file names follow the language.
// {…} marks the accent part of a caption.
const STR = {
  ja: {
    hook: { prefix: "AIが、", words: ["名前を付ける。", "まとめて整理。", "ことばで探す。", "ぜんぶPCの中で。"] },
    end: { tagline: "名前のないファイルに、名前を咲かせる。", sub: "無料・オープンソース ・ macOS / Windows" },
    mac: {
      app: "Finder", menus: ["ファイル", "編集", "表示", "移動", "ウインドウ", "ヘルプ"], clock: "12月1日(月)  10:24",
      sidebar: ["最近の項目", "アプリケーション", "デスクトップ", "書類", "ダウンロード"], sideHead: "よく使う項目",
      downloads: "ダウンロード", desktop: "デスクトップ",
      cols: ["名前", "変更日", "サイズ"], today: "今日 ", items: "項目",
      extTitle: (a, b) => `拡張子を“.${a}”から“.${b}”に変更してもよろしいですか？`,
      extBody: "この変更を行うと、書類がほかのアプリケーションで開かれる可能性があります。",
      keep: (a) => `“.${a}”のままにする`, use: (b) => `“.${b}”を使用`,
    },
    page: {
      brand: "TABI RAIL", done: "新幹線のご予約が完了しました", route: "東京 → 京都", date: "2026年12月20日（土）",
      time: "9:30 発 → 11:45 着", seat: "8号車 5A（指定席）", no: "予約番号  Q7K-2048", mail: "確認メールを送信しました",
      url: "ticket.example.jp/booking/complete",
    },
    s1: {
      // new: what the real 450M model named a crop of this page (2/2 runs; date from the file).
      old: "スクリーンショット 2026-12-01 10.24.38.png", new: "2026-12-01_新幹線の予約完了.png",
      folder: "スクショ置き場", note: "2026-11-28_会議メモ_新製品.png",
      cap: ["撮った瞬間、{名前が付く}", "画面の文字まで読んで、ぜんぶ PC の中で"],
    },
    s2: {
      rows: [
        ["download (1).pdf", "2026-11-30_御請求書_株式会社サンプル商事.pdf", "1.2 MB"],
        ["scan_0001.pdf", "2026-11-20_賃貸契約書_更新.pdf", "3.4 MB"],
        ["Document (3).docx", "2026-11-25_議事録_新製品発表会.docx", "86 KB"],
      ],
      keep: [["旅行の写真.zip", "昨日 18:12", "412 MB"], ["Namelia-macOS.zip", "昨日 9:40", "38 MB"]],
      cap: ["請求書は、{相手先まで}", "PDF・Word・Excel も、中身から名前に"],
    },
    s3: {
      folder: "スクショ置き場",
      rows: [
        ["IMG_3312.PNG", "2026-11-29_ラテアート_カフェ.png", "latte"],
        ["スクリーンショット 2026-11-27 21.03.11.png", "2026-11-27_チャット_旅行の相談.png", "chat"],
        ["IMG_3290.JPG", "2026-11-24_夕焼け_海辺.jpg", "beach"],
        ["画面収録 2026-11-20 14.12.05.mov", "2026-11-20_右クリック機能紹介.mov", "demo"],
        ["IMG_3255.HEIC", "2026-11-18_カレー_手作り.heic", "curry"],
        ["Untitled.png", "2026-11-15_ホワイトボード_企画会議.png", "board"],
      ],
      cap: ["散らかったフォルダも、{まとめて整理}", "確認して、チェックしたものだけ変更"],
    },
    s4: {
      base: "椿", others: ["旅行の写真.zip", "2026-11-30_御請求書_株式会社サンプル商事.pdf", "2026-11-25_議事録_新製品発表会.docx"],
      badge: "HEIC → JPEG に変換", backup: "元のファイルはバックアップ済み",
      cap: ["拡張子を変えれば、{中身も変わる}", ".heic → .jpg も .mov → .mp4 も。元のファイルはバックアップ"],
    },
    s5: {
      // Checked against the real engine (multilingual-e5-small): "invoice" → this file, 42%.
      query: "invoice",
      hits: [["2026-11-30_御請求書_株式会社サンプル商事.pdf", "~/Downloads", 42, "pdf", "書類", "2026-11-30"]],
      cap: ["{ことばで}探せる", "“invoice” でも、御請求書が見つかる"],
    },
    s6: {
      rows: [
        ["convert", "椿.HEIC", "椿.jpg", "たった今 · ~/Downloads"],
        ["rename", "Untitled.png", "2026-11-15_ホワイトボード_企画会議.png", "1 分前 · ~/Desktop/スクショ置き場"],
        ["rename", "画面収録 2026-11-20 14.12.05.mov", "2026-11-20_右クリック機能紹介.mov", "1 分前 · ~/Desktop/スクショ置き場"],
        ["rename", "IMG_3290.JPG", "2026-11-24_夕焼け_海辺.jpg", "1 分前 · ~/Desktop/スクショ置き場"],
        ["rename", "download (1).pdf", "2026-11-30_御請求書_株式会社サンプル商事.pdf", "3 分前 · ~/Downloads"],
        ["rename", "スクリーンショット 2026-12-01 10.24.38.png", "2026-12-01_新幹線の予約完了.png", "5 分前 · ~/Desktop"],
      ],
      cap: ["間違えても、{1クリックで元どおり}", "変更はすべて履歴に。上書きはしません"],
    },
    s7: {
      title: "ファイルの種類ごとに、{ちょうどいい名前}",
      cards: [
        ["写真", "IMG_5501.jpg", "2026-10-12_紅葉_嵐山.jpg", "autumn"],
        ["動画", "画面収録 2026-11-03 15.08.50.mov", "2026-11-03_検索機能のデモ.mov", "demo"],
        ["書類", "scan_0001.pdf", "2026-11-20_賃貸契約書_更新.pdf", "pdf"],
        ["音楽", "track01.mp3", "夜明けのワルツ.mp3", "music"],
      ],
      chips: ["完全ローカル", "GPU 不要", "無料・オープンソース"],
    },
  },

  en: {
    hook: { prefix: "Your files, ", words: ["named.", "tidied.", "found by meaning.", "all on your computer."] },
    end: { tagline: "Nameless files, now in bloom.", sub: "Free & open source · macOS / Windows" },
    mac: {
      app: "Finder", menus: ["File", "Edit", "View", "Go", "Window", "Help"], clock: "Mon Dec 1  10:24",
      sidebar: ["Recents", "Applications", "Desktop", "Documents", "Downloads"], sideHead: "Favorites",
      downloads: "Downloads", desktop: "Desktop",
      cols: ["Name", "Date Modified", "Size"], today: "Today at ", items: "items",
      extTitle: (a, b) => `Are you sure you want to change the extension from “.${a}” to “.${b}”?`,
      extBody: "If you make this change, your document may open in a different application.",
      keep: (a) => `Keep “.${a}”`, use: (b) => `Use “.${b}”`,
    },
    page: {
      brand: "TABI RAIL", done: "Your Shinkansen booking is confirmed", route: "Tokyo → Kyoto", date: "Sat, December 20, 2026",
      time: "Dep 9:30 → Arr 11:45", seat: "Car 8, Seat 5A (reserved)", no: "Booking no.  Q7K-2048", mail: "A confirmation email has been sent",
      url: "ticket.example.com/booking/complete",
    },
    s1: {
      // new: real output with name_language = en (2/2 runs).
      old: "Screenshot 2026-12-01 at 10.24.38.png", new: "2026-12-01_Your_Shinkansen_booking_is_confirmed.png",
      folder: "Old screenshots", note: "2026-11-28_Meeting_notes_new_product.png",
      cap: ["Take a screenshot, {it's named}", "It reads the text on screen — all on your computer"],
    },
    s2: {
      rows: [
        ["download (1).pdf", "2026-11-30_Invoice_Sample_Trading_Co.pdf", "1.2 MB"],
        ["scan_0001.pdf", "2026-11-20_Lease_renewal_agreement.pdf", "3.4 MB"],
        ["Document (3).docx", "2026-11-25_Minutes_product_launch.docx", "86 KB"],
      ],
      keep: [["Trip photos.zip", "Yesterday at 18:12", "412 MB"], ["Namelia-macOS.zip", "Yesterday at 9:40", "38 MB"]],
      cap: ["Invoices, {down to the sender}", "PDF, Word and Excel — named from what's inside"],
    },
    s3: {
      folder: "Old screenshots",
      rows: [
        ["IMG_3312.PNG", "2026-11-29_Latte_art_cafe.png", "latte"],
        ["Screenshot 2026-11-27 at 21.03.11.png", "2026-11-27_Chat_trip_planning.png", "chat"],
        ["IMG_3290.JPG", "2026-11-24_Sunset_beach.jpg", "beach"],
        ["Screen Recording 2026-11-20 at 14.12.05.mov", "2026-11-20_Right-click_feature_demo.mov", "demo"],
        ["IMG_3255.HEIC", "2026-11-18_Homemade_curry.heic", "curry"],
        ["Untitled.png", "2026-11-15_Whiteboard_planning_meeting.png", "board"],
      ],
      cap: ["Messy folders, {tidied in one go}", "Review first — only the checked files change"],
    },
    s4: {
      base: "Camellia", others: ["Trip photos.zip", "2026-11-30_Invoice_Sample_Trading_Co.pdf", "2026-11-25_Minutes_product_launch.docx"],
      badge: "Converted HEIC → JPEG", backup: "The original is backed up",
      cap: ["Change the extension, {change the file}", ".heic → .jpg, .mov → .mp4. The original is backed up."],
    },
    s5: {
      // Checked against the real engine: "rental contract" → this file, 42% (no shared words).
      query: "rental contract",
      hits: [["2026-11-20_Lease_renewal_agreement.pdf", "~/Downloads", 42, "pdf", "書類", "2026-11-20"]],
      cap: ["Find it {by meaning}", "Search “rental contract”, get the lease renewal agreement"],
    },
    s6: {
      rows: [
        ["convert", "Camellia.HEIC", "Camellia.jpg", "たった今 · ~/Downloads"],
        ["rename", "Untitled.png", "2026-11-15_Whiteboard_planning_meeting.png", "1 分前 · ~/Desktop/Old screenshots"],
        ["rename", "Screen Recording 2026-11-20 at 14.12.05.mov", "2026-11-20_Right-click_feature_demo.mov", "1 分前 · ~/Desktop/Old screenshots"],
        ["rename", "IMG_3290.JPG", "2026-11-24_Sunset_beach.jpg", "1 分前 · ~/Desktop/Old screenshots"],
        ["rename", "download (1).pdf", "2026-11-30_Invoice_Sample_Trading_Co.pdf", "3 分前 · ~/Downloads"],
        ["rename", "Screenshot 2026-12-01 at 10.24.38.png", "2026-12-01_Your_Shinkansen_booking_is_confirmed.png", "5 分前 · ~/Desktop"],
      ],
      cap: ["Changed your mind? {One click back}", "Every change is recorded. Nothing is overwritten."],
    },
    s7: {
      title: "The right name, {for every kind of file}",
      cards: [
        ["Photos", "IMG_5501.jpg", "2026-10-12_Autumn_leaves_Arashiyama.jpg", "autumn"],
        ["Videos", "Screen Recording 2026-11-03 at 15.08.50.mov", "2026-11-03_Search_feature_demo.mov", "demo"],
        ["Documents", "scan_0001.pdf", "2026-11-20_Lease_renewal_agreement.pdf", "pdf"],
        ["Music", "track01.mp3", "Dawn Waltz.mp3", "music"],
      ],
      chips: ["Fully local", "No GPU needed", "Free & open source"],
    },
  },
};
