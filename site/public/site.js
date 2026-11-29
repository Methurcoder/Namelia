// Namelia download page (based on Castor's): picks the right file from the latest GitHub
// Release for this computer and explains the rest. Japanese lives in the HTML; English below.
// Without the GitHub API the buttons open the Release page.
(() => {
  "use strict";
  const REPO = "Methurcoder/Namelia";
  const RELEASES = `https://github.com/${REPO}/releases/latest`;

  const EN = {
    "nav.features": "Features", "nav.download": "Download",
    "hero.tagline": "Screenshots, photos and videos — AI names them, words find them.",
    "hero.lead": "Turn “Screenshot 2026-11-29 235838.png” into a name that says what’s inside. Everything runs on your computer.",
    "hero.cta": "Download free", "hero.github": "View on GitHub",
    "demo.title": "Names like these",
    "f1.title": "New screenshots get named", "f1.text": "Namelia watches Desktop and Downloads and renames only machine-made names like “IMG_1234”.",
    "f2.title": "Videos, by what’s in them", "f2.text": "It looks at several scenes. For an event, the event name comes before the speaker.",
    "f3.title": "Right-click to rename", "f3.text": "“Name with Namelia…” lets you pick an AI suggestion or type your own — for many files at once.",
    "f4.title": "Find files in plain words", "f4.text": "Search “last year’s invoice” or “beach photo”. Spotlight on Mac, Ctrl + Alt + N on Windows.",
    "f5.title": "Undo anytime", "f5.text": "Any name can go back with “Restore original name”. Nothing is ever overwritten.",
    "f6.title": "Change the extension, change the format", "f6.text": "Turn it on in Settings: rename .png to .jpg and the file is converted. If that fails, it’s put back safely.",
    "dl.title": "Download", "dl.loading": "Checking the latest version…",
    "dl.release": "Latest: {v}", "dl.failed": "Could not reach GitHub. The buttons open the Release page.",
    "dl.mobile": "Namelia is a desktop app. Open this page on a Mac or Windows PC.",
    "mac.req": "macOS 15 or later · Apple silicon (M1 or later)", "mac.button": "Download for Mac",
    "mac.s1": "In Terminal: brew install llama.cpp ffmpeg (used to run the AI)",
    "mac.s2": "Open the downloaded zip and move Namelia to Applications",
    "mac.s3": "Preview build only: on first launch, allow it in System Settings › Privacy & Security › Open Anyway",
    "mac.s4": "Start from the icon in the menu bar",
    "mac.video": "Watch the first-launch steps",
    "win.req": "Windows 10 / 11 (64-bit) · 8 GB RAM recommended · no GPU needed", "win.button": "Download for Windows",
    "win.s1": "Extract the downloaded zip and open Namelia.exe",
    "win.s2": "If “Windows protected your PC” appears, choose More info › Run anyway",
    "win.s3": "If asked for the Visual C++ runtime, follow the prompt to install it",
    "win.s4": "If files aren’t renamed, allow Namelia in Windows Security (second half of the video)",
    "win.video": "Watch the first-launch steps",
    "files.title": "Which file on the Release page is which",
    "files.lead": "The buttons above are all most people need. The Release page lists these files:",
    "files.name": "File", "files.use": "Purpose",
    "more.title": "AI models, signing and removal",
    "more.model": "The first rename downloads LFM3-Omni-2B (about 1.4 GB) and the first search d1-2B (about 1.3 GB) from Hugging Face. After that Namelia works offline. Lighter models are available in Settings.",
    "more.sign": "The Windows build and the Mac preview build are not signed by Microsoft or Apple yet, so the OS asks for confirmation on first launch.",
    "more.remove": "To remove Namelia, quit it and delete the app. On Windows, run “namelia-cli.exe uninstall” in its folder to remove the right-click items too.",
    "more.help": "If something goes wrong, tell us in GitHub Issues.",
    "safe.title": "Made to be safe to use",
    "safe.local": "Your files stay on your computer", "safe.local.text": "Text recognition and the AI run only on this PC. No summaries or embeddings are stored.",
    "safe.undo": "Every change can be undone", "safe.undo.text": "All renames are recorded and can be restored. Files are backed up before format conversion.",
    "safe.free": "Free and open source", "safe.free.text": "All source code is on GitHub (MIT License).",
    "faq.title": "FAQ",
    "faq.q1": "Will it rename my important files?", "faq.a1": "It only renames machine-made names like “IMG_1234” or “Screenshot …” automatically, and only in the folders you choose.",
    "faq.q2": "Do I need a GPU?", "faq.a2": "No. It runs on the CPU and memory (about 2 GB while the model is in use) and unloads the model when idle.",
    "faq.q3": "Can names be in Japanese or English?", "faq.a3": "Yes — Japanese, English, or follow the system. Search works in either language.",
    "faq.q4": "Does it cost anything?", "faq.a4": "No. The AI runs locally too, so there are no usage fees.",
    "foot.skin": "Change the look", "foot.auto": "Auto",
    "foot.license": "License (MIT)", "foot.issues": "Contact (Issues)", "foot.castor": "Castor (a desktop companion)",
    "badge": "Your computer",
    "star.pill": "Star",
    "thanks.title": "Your download has started",
    "thanks.text": "While you wait, a ★ on GitHub would mean a lot — Namelia is made by one person.",
    "thanks.star": "Star it", "thanks.later": "Later",
  };
  const JA_EXTRA = {
    "dl.release": "最新版: {v}", "dl.failed": "GitHub に接続できませんでした。ボタンから Release ページを開けます。",
    "badge": "このパソコン",
  };

  // What each Release file is for, by name pattern (first match per OS wins).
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

  let release = null;
  let releaseFailed = false;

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
    // Japanese strings come from our own HTML (may contain <code>); English is plain text.
    document.querySelectorAll("[data-t]").forEach((el) => {
      if (language === "en" && EN[el.dataset.t]) el.textContent = EN[el.dataset.t];
      else el.innerHTML = JA[el.dataset.t];
    });
    document.getElementById("lang").textContent = language === "ja" ? "English" : "日本語";
    const promo = document.getElementById("promo");
    const promoSource = `assets/promo-${language}.mp4`;
    if (!promo.src.endsWith(promoSource)) { promo.src = promoSource; promo.play().catch(() => {}); }
    document.querySelectorAll("video[data-src]").forEach((v) => {
      const src = v.dataset.src.replace("{lang}", language);
      if (!v.src.endsWith(src)) v.src = src;
    });
    document.querySelectorAll(".platform .os").forEach((title) => title.setAttribute("data-badge", t("badge")));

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
    const mac = pick("mac");
    const win = pick("win");
    setButton("mac", mac);
    setButton("win", win);
    // The "Open Anyway" step only applies to the unsigned preview build.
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
        tag.className = "tag rec";
        tag.textContent = language === "ja" ? "おすすめ" : "Recommended";
        file.appendChild(tag);
      }
      const use = document.createElement("td");
      use.textContent = info ? info[language] : (language === "ja" ? "その他" : "Other");
      row.append(file, use);
      table.appendChild(row);
    }
    renderStars();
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

  // The Mac walkthrough appears once its video is published next to this page.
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

  // The night sky drifts slowly, and further as the page scrolls (as on Castor's site).
  (() => {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const layers = [["far", 340, 0.05, 3], ["mid", 520, 0.12, 6], ["near", 760, 0.26, 10]].map(([name, tile, scroll, drift]) =>
      ({ el: document.querySelector(`.stars.${name}`), tile, scroll, drift }));
    function frame(now) {
      const y = scrollY, t = now / 1000;
      for (const layer of layers) {
        const dx = layer.tile - ((y * layer.scroll * 0.4 + t * layer.drift) % layer.tile);
        const dy = layer.tile - ((y * layer.scroll + t * layer.drift * 0.35) % layer.tile);
        layer.el.style.transform = `translate3d(${dx.toFixed(1)}px, ${dy.toFixed(1)}px, 0)`;
      }
      requestAnimationFrame(frame);
    }
    requestAnimationFrame(frame);
  })();

  // Sections rise in once; the demo rows switch to their new names one by one.
  (() => {
    const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const demo = document.querySelector(".demo-list");
    if (reduce || !("IntersectionObserver" in window)) { demo.classList.add("renamed"); return; }
    const targets = document.querySelectorAll(".features article, .download > *, .safety, .faq, .rename-demo h2");
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) if (entry.isIntersecting) { entry.target.classList.add("in"); observer.unobserve(entry.target); }
    }, { threshold: 0.12, rootMargin: "0px 0px -6% 0px" });
    targets.forEach((target, i) => {
      target.classList.add("reveal");
      target.style.transitionDelay = `${(i % 3) * 80}ms`;
      observer.observe(target);
    });
    new IntersectionObserver((entries, o) => {
      if (entries.some((e) => e.isIntersecting)) { setTimeout(() => demo.classList.add("renamed"), 400); o.disconnect(); }
    }, { threshold: 0.5 }).observe(demo);
  })();

  // Skin switch: Auto follows the device; a choice is remembered.
  const skinInputs = document.querySelectorAll('.seg input[name="ui"]');
  let savedSkin = null;
  try { savedSkin = localStorage.getItem("namelia-ui"); } catch (_) { /* private mode */ }
  const hashSkin = ["liquid", "material", "winui"].includes(location.hash.slice(1)) ? location.hash.slice(1) : null;
  skinInputs.forEach((input) => {
    input.checked = input.value === (hashSkin || savedSkin || "auto");
    input.addEventListener("change", () => {
      const skin = input.value === "auto" ? window.__nameliaDevice : input.value;
      document.documentElement.dataset.ui = skin;
      try { input.value === "auto" ? localStorage.removeItem("namelia-ui") : localStorage.setItem("namelia-ui", input.value); } catch (_) { /* private mode */ }
    });
  });

  // Stars: shown with the live count (once it helps), offered once after a download.
  let stars = null;
  function renderStars() {
    if (stars === null || stars < 10) return;
    document.querySelectorAll(".star-count").forEach((el) => { el.textContent = stars.toLocaleString(); el.hidden = false; });
  }
  const thanks = document.getElementById("thanks");
  const remembered = (key) => { try { return localStorage.getItem(key) === "1"; } catch (_) { return false; } };
  const remember = (key) => { try { localStorage.setItem(key, "1"); } catch (_) { /* private mode */ } };
  const closeThanks = () => { thanks.hidden = true; remember("namelia.thanks"); };
  ["btn-mac", "btn-win"].forEach((id) => document.getElementById(id).addEventListener("click", () => {
    if (remembered("namelia.thanks") || remembered("namelia.starred")) return;
    setTimeout(() => { thanks.hidden = false; }, 1200);
  }));
  document.getElementById("thanksLater").addEventListener("click", closeThanks);
  document.querySelectorAll("[data-star-link]").forEach((link) => link.addEventListener("click", () => {
    remember("namelia.starred");
    if (!thanks.hidden) closeThanks();
  }));
  document.addEventListener("keydown", (event) => { if (event.key === "Escape" && !thanks.hidden) closeThanks(); });

  render();
  fetch(`https://api.github.com/repos/${REPO}`, { headers: { Accept: "application/vnd.github+json" } })
    .then((response) => (response.ok ? response.json() : Promise.reject(response.status)))
    .then((data) => { if (typeof data.stargazers_count === "number") { stars = data.stargazers_count; renderStars(); } })
    .catch(() => { /* the links still work without the count */ });
  fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: "application/vnd.github+json" } })
    .then((response) => (response.ok ? response.json() : Promise.reject(response.status)))
    .then((data) => { release = data; render(); })
    .catch(() => { releaseFailed = true; render(); });
})();
