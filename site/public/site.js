// Namelia download page: picks the right file from the latest GitHub Release for this
// computer and explains the rest. Japanese lives in the HTML; English below.
(() => {
  "use strict";
  const REPO = "Methurcoder/Namelia";
  const RELEASES = `https://github.com/${REPO}/releases/latest`;

  const EN = {
    "nav.story": "How it works", "nav.features": "Features", "nav.download": "Download", "star.pill": "GitHub",
    "hero.eyebrow": "A name born from the camellia",
    "hero.tagline": "Nameless files, now in bloom.",
    "hero.lead": "“Screenshot 2026-11-29 235838.png”, “New Recording 3.m4a” — AI looks, listens and names them. All on your computer.",
    "hero.cta": "Download free", "hero.more": "See how it works",
    "pill.kinds": "Photos · videos · PDF · Office · audio", "pill.convert": "Change the extension, change the format",
    "pill.undo": "Every change can be undone", "pill.local": "No GPU · fully local · free",
    "s6.kind": "Format conversion", "s6.title": "Change the extension, change the file.",
    "s6.text": ".heic to .jpg, .mov to .mp4 — just edit the name and the file itself is converted. The original is backed up, and if anything fails it’s put back as it was.",
    "s6.note": "(now a real JPEG)",
    "t.kicker": "From day one", "t.title": "Tidy a messy folder in one go.",
    "t.text": "Pick your Desktop or screenshot folder. Namelia finds the machine-named files and shows the names AI would give them. Only the ones you check are renamed — nothing changes until then.",
    "t.s1": "Pick a folder", "t.s2": "Review before and after", "t.s3": "Rename the checked ones at once",
    "t.mock": "Tidy “Desktop” — 5 files", "t.hint": "Undo anytime from History", "t.apply": "Rename 4 files",
    "f7.title": "Your naming style", "f7.text": "Date or no date, before or after, _ or - or spaces, Japanese or English: <code>2026-11-29_Invoice</code>, <code>Invoice-Yamada</code>, <code>Invoice 20261129</code>.",
    "s1.kind": "Photos & screenshots", "s1.title": "Photos.", "s1.text": "It reads what’s in the picture and the text on it.",
    "s2.kind": "Videos & screen recordings", "s2.title": "Videos.", "s2.text": "It watches several scenes. For an event, the event name comes before the speaker.",
    "s3.kind": "PDF · Word · PowerPoint · Excel", "s3.title": "Documents.", "s3.text": "From the first page and the text: what kind of document, and for whom. Scanned PDFs too.",
    "s4.kind": "Voice memos · recordings · music", "s4.title": "Audio.", "s4.text": "It listens to recordings. Music with a title keeps its title.",
    "s5.kind": "Search", "s5.title": "And words find them.", "s5.text": "“last year’s invoice”, “beach photo”, “the DevDay video” — in English or Japanese.",
    "f.title": "What it does",
    "f1.title": "Automatically, as files arrive", "f1.text": "Namelia watches Desktop and Downloads and renames only machine-made names like “IMG_1234” or “Untitled”.",
    "f2.title": "Whole folders at once", "f2.text": "Existing files too: review before and after, then rename only the ones you check. Or right-click › “Name with Namelia…”.",
    "f3.title": "Find in plain words", "f3.text": "Search from the Namelia menu bar icon on Mac or press Ctrl + Alt + N on Windows. Filter by kind or folder.",
    "f4.title": "One-click undo from History", "f4.text": "Every rename and conversion is kept in History and can be undone anytime. Nothing is ever overwritten.",
    "f5.title": "Hands off data files", "f5.text": "JSON, JSONL, CSV, config files and code — anything other programs rely on by name — are never renamed.",
    "f6.title": "Change the extension, change the format", "f6.text": ".heic → .jpg, .png → .webp, .mov → .mp4, .wav → .m4a. Edit the name and the file really becomes that format — no converter app needed. The original is backed up, and a failed conversion is put back as it was.",
    "dl.title": "Download", "dl.loading": "Checking the latest version…",
    "dl.release": "Latest: {v}", "dl.failed": "Could not reach GitHub. The buttons open the Release page.",
    "dl.mobile": "Namelia is a desktop app. Open this page on a Mac or Windows PC.",
    "badge": "Your computer",
    "mac.req": "macOS 15 or later · Apple silicon (M1 or later)", "mac.button": "Download for Mac",
    "mac.s2": "Open the downloaded zip and move Namelia to Applications (the AI runtime is included — nothing else to install)",
    "mac.s3": "Preview build only: on first launch, allow it in System Settings › Privacy & Security › Open Anyway",
    "mac.s4": "Click “Tidy a folder…” on the welcome screen to try it right away", "mac.video": "Watch the first-launch steps",
    "win.req": "Windows 10 / 11 (64-bit) · 8 GB RAM recommended · no GPU needed", "win.button": "Download for Windows",
    "win.s1": "Extract the downloaded zip and open Namelia.exe (the AI runtime is included)",
    "win.s2": "If “Windows protected your PC” appears, choose More info › Run anyway",
    "win.s3": "If asked for the Visual C++ runtime, follow the prompt to install it",
    "win.s4": "If files aren’t renamed, allow Namelia in Windows Security (second half of the video)",
    "win.video": "Watch the first-launch steps",
    "files.title": "Which file on the Release page is which", "files.name": "File", "files.use": "Purpose",
    "more.title": "AI models, signing and removal",
    "more.model": "The first rename downloads LFM2.5-VL-450M (about 330 MB) and the first search a search model (about 130 MB) from Hugging Face; d1-2B (about 1.3 GB) is added when search needs to compare candidates. After that Namelia works offline. In Settings you can switch to LFM3-Omni-2B (about 1.4 GB), which also listens to recordings.",
    "more.sign": "The Windows build and the Mac preview build are not signed by Microsoft or Apple yet, so the OS asks for confirmation on first launch.",
    "more.remove": "To remove Namelia, quit it and delete the app. On Windows, run “namelia-cli.exe uninstall” in its folder to remove the right-click items too.",
    "safe.title": "Made to be safe to use",
    "safe.local": "Your files stay on your computer", "safe.local.text": "Text recognition and the AI run only on this PC. The search index (embeddings) is kept on this PC and never uploaded.",
    "safe.undo": "Every change can be undone", "safe.undo.text": "All renames are recorded and can be restored. Files are backed up before format conversion.",
    "safe.free": "Free and open source", "safe.free.text": "All source code is on GitHub (MIT License).",
    "faq.title": "FAQ",
    "faq.q1": "Will it rename my important files?", "faq.a1": "It only renames machine-made names like “IMG_1234”, “Screenshot …” or “New Recording” automatically, and only in the folders you choose.",
    "faq.q2": "Do I need a GPU?", "faq.a2": "No. It runs on the CPU and memory (about 2 GB while the model is in use) and unloads the model when idle.",
    "faq.q3": "Can names be in Japanese or English?", "faq.a3": "Yes — Japanese, English, or follow the system. Search works in either language.",
    "faq.q4": "Does it cost anything?", "faq.a4": "No. The AI runs locally too, so there are no usage fees.",
    "foot.license": "License (MIT)", "foot.issues": "Contact (Issues)", "foot.castor": "Castor (a desktop companion)",
  };
  const JA_EXTRA = { "dl.release": "最新版: {v}", "dl.failed": "GitHub に接続できませんでした。ボタンから Release ページを開けます。" };

  const FILES = [
    { match: /^Namelia-macOS\.zip$/, ja: "Mac 版（Apple の公証済み）。開いてアプリケーションへ", en: "Mac app (notarized by Apple). Open it and move to Applications", os: "mac" },
    { match: /^Namelia-macOS-Preview\.zip$/, ja: "Mac 版のプレビュー（署名なし）。最初の起動だけ OS の確認が出ます", en: "Mac preview (unsigned). The OS asks once on first launch", os: "mac" },
    { match: /^Namelia-Windows-x64\.zip$/, ja: "Windows 版（64 ビット）。展開して Namelia.exe を開く", en: "Windows app (64-bit). Extract it and open Namelia.exe", os: "win" },
  ];

  let language = (navigator.language || "ja").toLowerCase().startsWith("ja") ? "ja" : "en";
  try { language = localStorage.getItem("namelia.lang") || language; } catch (_) { /* private mode */ }
  const JA = {};
  document.querySelectorAll("[data-t]").forEach((el) => { JA[el.dataset.t] = el.innerHTML; });
  Object.assign(JA, JA_EXTRA);
  const t = (key, v) => ((language === "en" ? EN : JA)[key] || JA[key] || key).replace("{v}", v || "");

  let release = null, releaseFailed = false;

  function detectOS() {
    const platform = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
    const agent = navigator.userAgent || "";
    if (/android|iphone|ipad|ipod/i.test(agent) || (navigator.userAgentData && navigator.userAgentData.mobile)) return "mobile";
    if (/mac/i.test(platform) || /Macintosh/.test(agent)) return "mac";
    if (/win/i.test(platform) || /Windows/.test(agent)) return "win";
    return "other";
  }

  function render() {
    document.documentElement.lang = language;
    document.querySelectorAll("[data-t]").forEach((el) => {
      if (language === "en" && EN[el.dataset.t]) el.innerHTML = EN[el.dataset.t]; // static strings defined above
      else el.innerHTML = JA[el.dataset.t];
    });
    document.getElementById("lang").textContent = language === "ja" ? "English" : "日本語";
    const promo = document.getElementById("promo");
    const src = `assets/promo-${language}.mp4`;
    if (!promo.src.endsWith(src)) { promo.src = src; promo.play().catch(() => {}); }
    document.querySelectorAll("video[data-src]").forEach((v) => {
      const s = v.dataset.src.replace("{lang}", language);
      if (!v.src.endsWith(s)) v.src = s;
    });

    const line = document.getElementById("releaseLine");
    if (release) line.textContent = t("dl.release", release.name || release.tag_name);
    else if (releaseFailed) line.textContent = t("dl.failed");

    const assets = release ? release.assets : [];
    const pick = (os) => {
      for (const f of FILES.filter((f) => f.os === os)) {
        const a = assets.find((x) => f.match.test(x.name));
        if (a) return a;
      }
      return null;
    };
    const mac = pick("mac"), win = pick("win");
    setButton("mac", mac);
    setButton("win", win);
    document.getElementById("macPreviewStep").hidden = !!(mac && mac.name === "Namelia-macOS.zip");

    const table = document.getElementById("fileTable");
    table.innerHTML = "";
    const recommended = [mac, win].filter(Boolean).map((a) => a.name);
    const names = assets.length ? assets.map((a) => a.name) : FILES.map((f) => f.match.source.replace(/\\|\^|\$/g, ""));
    for (const name of names) {
      const info = FILES.find((f) => f.match.test(name));
      const row = document.createElement("tr");
      const file = document.createElement("td");
      const code = document.createElement("code");
      code.textContent = name;
      file.appendChild(code);
      if (recommended.includes(name)) {
        const tag = document.createElement("span");
        tag.className = "tag";
        tag.textContent = language === "ja" ? "おすすめ" : "Recommended";
        file.appendChild(tag);
      }
      const use = document.createElement("td");
      use.textContent = info ? info[language] : (language === "ja" ? "その他" : "Other");
      row.append(file, use);
      table.appendChild(row);
    }
  }

  function setButton(os, asset) {
    const button = document.getElementById(`btn-${os}`);
    const label = document.getElementById(`file-${os}`);
    if (asset) {
      button.href = asset.browser_download_url;
      label.textContent = `${asset.name} · ${(asset.size / 1e6).toFixed(0)} MB`;
    } else {
      button.href = RELEASES;
      label.textContent = release ? "" : "GitHub Releases";
    }
  }

  fetch("assets/first-launch-mac-ja.mp4", { method: "HEAD" })
    .then((r) => { if (r.ok) document.getElementById("macVideo").hidden = false; })
    .catch(() => {});

  const os = detectOS();
  if (os === "mac" || os === "win") {
    const card = document.getElementById(`card-${os}`);
    card.classList.add("detected");
    card.parentElement.prepend(card);
  } else {
    document.querySelector(".platforms").classList.add("none");
    if (os === "mobile") document.getElementById("mobileNotice").hidden = false;
  }

  document.getElementById("lang").addEventListener("click", () => {
    language = language === "ja" ? "en" : "ja";
    try { localStorage.setItem("namelia.lang", language); } catch (_) { /* private mode */ }
    render();
  });

  // Nav gains a background once the hero is left behind.
  const nav = document.getElementById("nav");
  const onScroll = () => nav.classList.toggle("solid", scrollY > innerHeight * 0.6);
  addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  // Story steps and cards rise in as they come into view.
  if ("IntersectionObserver" in window) {
    const io = new IntersectionObserver((entries) => {
      for (const e of entries) if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); }
    }, { threshold: 0.35 });
    document.querySelectorAll(".story .step").forEach((el) => io.observe(el));
    const io2 = new IntersectionObserver((entries) => {
      for (const e of entries) if (e.isIntersecting) { e.target.classList.add("in"); io2.unobserve(e.target); }
    }, { threshold: 0.12 });
    document.querySelectorAll(".grid article, .platform, .faq details, .film, .section-title").forEach((el, i) => {
      el.classList.add("reveal");
      el.style.transitionDelay = `${(i % 3) * 80}ms`;
      io2.observe(el);
    });
  } else {
    document.querySelectorAll(".story .step").forEach((el) => el.classList.add("in"));
  }

  render();
  fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: "application/vnd.github+json" } })
    .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
    .then((data) => { release = data; render(); })
    .catch(() => { releaseFailed = true; render(); });
})();
