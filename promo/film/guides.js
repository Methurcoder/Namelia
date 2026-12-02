// First-launch guides: macOS (Gatekeeper → Open Anyway) and Windows (SmartScreen → Run anyway,
// then Controlled folder access). Built from the same parts as the promo; every account name and
// file name is a placeholder.

/** World-space centre / box of an element (layout runs before any camera transform is applied). */
const centerOf = (el) => { const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; };
const rectOf = (el) => el.getBoundingClientRect();

function stepCap(hud, n, [title, sub]) {
  const el = h("div", "caption step" + (n ? "" : " nonum"), `<span class="num">${n || ""}</span><div><div class="cap-title">${esc(title)}</div>${sub ? `<div class="cap-sub">${esc(sub)}</div>` : ""}</div>`);
  hud.append(el);
  el.frame = (t, tin, tout) => {
    const k = prog(t, tin, tin + 0.45, E.out) * (1 - prog(t, tout - 0.3, tout, E.in));
    vis(el, k);
    el.style.transform = `translateY(${(1 - k) * 22}px)`;
  };
  return el;
}
/** A gold ring that pulses around a target (placed in layout()). */
function ringAround(world, target, pad = 8) {
  const r = h("div", "ring");
  world.append(r);
  r.place = () => { const b = rectOf(target); box(r, b.left - pad, b.top - pad, b.width + pad * 2, b.height + pad * 2); };
  r.frame = (t, a, b = 99) => { const k = prog(t, a, a + 0.3, E.out) * (1 - prog(t, b, b + 0.2)); vis(r, k * (0.75 + 0.25 * Math.sin(t * 7))); };
  return r;
}
function titleCard(title, sub, dur = 3.0, seed = 31) {
  const { el, world } = stageScene("dark");
  world.append(h("div", "glow"));
  const drift = new Drift(world, 22, seed);
  const icon = h("img", "end-icon"); icon.src = APP_ICON; icon.style.top = "300px";
  const tt = h("div", "guide-title", `<span>${esc(title)}</span>`); tt.style.top = "500px";
  const ss = h("div", "guide-sub", esc(sub)); ss.style.top = "610px";
  world.append(icon, tt, ss);
  return {
    el, dur,
    layout() {
      // long titles (English) shrink to fit the frame
      let size = 72;
      tt.style.whiteSpace = "nowrap";
      while (tt.firstChild.offsetWidth > 1680 && size > 44) { size -= 2; tt.style.fontSize = size + "px"; }
    },
    frame(t) {
      drift.frame(t + seed);
      const k = prog(t, 0, 0.5, E.out);
      vis(icon, k); icon.style.transform = `scale(${0.88 + 0.12 * k})`;
      [[tt, 0.15], [ss, 0.35]].forEach(([e, a]) => { const q = prog(t, a, a + 0.5, E.out); vis(e, q); e.style.transform = `translateY(${(1 - q) * 20}px)`; });
    },
  };
}

// ================================================================ macOS pieces
const GK_ICON = `<svg viewBox="0 0 108 108" width="108" height="108"><defs><linearGradient id="gkg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#eef0f3"/><stop offset="1" stop-color="#b9bfc8"/></linearGradient></defs>
  <rect x="4" y="4" width="90" height="90" rx="21" fill="url(#gkg)"/><circle cx="49" cy="49" r="31" fill="#4d5259"/><circle cx="49" cy="49" r="25" fill="#2f3237"/>
  ${Array.from({ length: 24 }, (_, i) => `<path d="M49 21v5" stroke="#8d939b" stroke-width="1.6" transform="rotate(${i * 15} 49 49)"/>`).join("")}
  <circle cx="49" cy="49" r="13" fill="#6f757d"/><circle cx="49" cy="49" r="5" fill="#2f3237"/><path d="M49 11l-4 6h8z" fill="#2f3237"/>
  <circle cx="12" cy="12" r="2.4" fill="#9aa0a8"/><circle cx="86" cy="12" r="2.4" fill="#9aa0a8"/><circle cx="12" cy="86" r="2.4" fill="#9aa0a8"/>
  <path d="M80 60L104 102H56Z" fill="#f6c413" stroke="#fff" stroke-width="3.5" stroke-linejoin="round"/><rect x="77.6" y="74" width="4.8" height="15" rx="2.4" fill="#1c1c1e"/><circle cx="80" cy="95" r="3" fill="#1c1c1e"/></svg>`;
const AUTH_ICON = `<svg viewBox="0 0 110 100" width="110" height="100"><circle cx="46" cy="46" r="44" fill="#f2f2f4"/>
  <rect x="28" y="44" width="36" height="28" rx="5" fill="#111"/><path d="M34 44v-9a12 12 0 0 1 24 0v9" fill="none" stroke="#111" stroke-width="6"/>
  <rect x="62" y="52" width="44" height="44" rx="11" fill="#2f7cf6"/>
  <path d="M75 86c-4-4-6-9-6-14v-9a2.5 2.5 0 0 1 5 0v6-12a2.5 2.5 0 0 1 5 0v10-12a2.5 2.5 0 0 1 5 0v12-10a2.5 2.5 0 0 1 5 0v14l2-4a2.5 2.5 0 0 1 4 2l-4 9c-2 5-6 8-11 8z" fill="#fff"/></svg>`;

function gkAlert(world, { title, body, buttons }) {
  const el = h("div", "gk abs");
  el.innerHTML = `<span class="help">?</span><div class="gi">${GK_ICON}</div><b>${esc(title)}</b><p>${esc(body)}</p><div class="gb">${buttons.map(([label, cls]) => `<span class="${cls || ""}">${esc(label)}</span>`).join("")}</div>`;
  world.append(el);
  el.btn = (i) => el.querySelectorAll(".gb span")[i];
  return el;
}
function macFinder(world, selectedFrom = 99) {
  const f = finderWin(world, { x: 250, y: 140, w: 1420, h: 760, title: L.mac.downloads, sel: 4 });
  f.content.innerHTML = `<div class="f-cols">${GM.cols.map((c, i) => `<span${i === 2 ? ' style="text-align:right"' : ""}>${esc(c)}</span>`).join("")}</div><div class="rows"></div>`;
  const rows = GM.rows.map(([kind, name, date, size, type]) => {
    const r = h("div", "f-row");
    const nm = h("span", "nm");
    if (kind === "app") { const i = h("img", "app-ico"); i.src = APP_ICON; nm.append(i); } else nm.append(thumb(kind, 26));
    nm.append(h("span", "", esc(name)));
    r.append(nm, h("span", "dt", esc(date)), h("span", "sz", esc(size)), h("span", "dt", esc(type)));
    f.content.querySelector(".rows").append(r);
    return r;
  });
  return { ...f, app: rows[1], frame: (t) => rows[1].classList.toggle("sel", t >= selectedFrom) };
}
function settingsWin(world) {
  const el = h("div", "mac-win ss-win");
  box(el, 240, 80, 1440, 930);
  const side = GM.side.map((s) => s ? `<div class="ss-item"><span class="ss-ico ic-${s[1]}"><i></i></span>${esc(s[0])}</div>` : `<div class="ss-gap"></div>`).join("");
  const P = GM.privacy, G = GM.general;
  const rows = (list) => list.map(([a, v]) => `<div class="ss-row"><span class="ss-ico ic-blue"><i></i></span><span>${esc(a)}${v ? `<span class="sub">${esc(v)}</span>` : ""}</span><span class="chev" style="margin-left:auto">›</span></div>`).join("");
  el.innerHTML = `<div class="ss-side"><div class="lights" style="margin:0 6px"><i></i><i></i><i></i></div><div class="ss-search">⌕ ${esc(GM.search)}</div>${side}</div>
    <div class="ss-main"><div class="ss-bar"><span class="ss-nav">‹ <span style="opacity:.3">|</span> <span style="opacity:.4">›</span></span><b class="ss-title"></b></div>
      <div class="ss-page general"><div class="ss-card ss-hero"><div class="big ic-gray" style="display:grid;place-items:center"><i style="width:44px;height:44px;border-radius:50%;border:6px solid #fff"></i></div><h3>${esc(G.title)}</h3><p>${esc(G.desc)}</p></div>
        ${G.groups.map((g) => `<div class="ss-card">${g.map((a) => `<div class="ss-row"><span class="ss-ico ic-gray"><i></i></span>${esc(a)}<span class="chev" style="margin-left:auto">›</span></div>`).join("")}</div>`).join("")}</div>
      <div class="ss-page privacy"><div class="ss-card" style="padding:18px 20px;display:flex;gap:16px"><span class="ss-ico ic-blue" style="width:44px;height:44px;border-radius:12px"><i></i></span><div><b style="font-size:20px">${esc(P.head)}</b><p style="font-size:16px;color:#98989d;line-height:1.5;margin-top:4px">${esc(P.headDesc)} <span style="color:#4c9bff">${esc(P.more)}</span></p></div></div>
        <div class="ss-card"><div class="ss-row"><span class="ss-ico ic-blue"><i></i></span>${esc(P.loc[0])}<span class="val">${esc(P.loc[1])}</span><span class="chev">›</span></div></div>
        <div class="ss-card">${rows(P.list)}</div>
        <div class="ss-card"><div class="ss-row"><span class="ss-ico ic-purple"><i></i></span>${esc(P.report[0])}<span class="val">${esc(P.report[1])}</span><span class="chev">›</span></div></div>
        <div class="ss-h">${esc(P.security)}</div>
        <div class="ss-card"><div class="ss-row">${esc(P.allow[0])}<span class="ss-pop">${esc(P.allow[1])} ⌃⌄</span></div></div>
        <div class="ss-card ss-blocked"><div class="top"><span style="flex:1">${esc(P.blocked)}</span><span class="ss-btn open">${esc(P.open)}</span></div><p>${esc(P.blockedDesc)}</p></div>
        <div class="ss-card">${P.after.map(([a, v]) => `<div class="ss-row"><span class="ss-ico ic-gray"><i></i></span>${esc(a)}<span class="val">${esc(v)}</span><span class="chev">›</span></div>`).join("")}</div>
        <div class="ss-card"><div class="ss-row"><span class="ss-ico ic-blue"><i></i></span>${esc(P.lockdown[0])}<span class="val">${esc(P.lockdown[1])}</span><span class="chev">›</span></div></div></div></div>`;
  world.append(el);
  const items = [...el.querySelectorAll(".ss-item")];
  const gen = el.querySelector(".ss-page.general"), pri = el.querySelector(".ss-page.privacy"), title = el.querySelector(".ss-title");
  const iGen = 0, iPri = GM.side.filter(Boolean).findIndex((s) => s[0] === P.title);
  return {
    el, privacyItem: items[iPri], open: el.querySelector(".ss-btn.open"), blocked: el.querySelector(".ss-blocked"), pri,
    /** page: 0 = General, 1 = Privacy (k = crossfade), scroll in px */
    show(page, scroll = 0) {
      items.forEach((it, i) => it.classList.toggle("on", i === (page < 0.5 ? iGen : iPri)));
      vis(gen, 1 - page); vis(pri, page);
      pri.style.transform = `translateY(${-scroll}px)`;
      title.textContent = page > 0.5 ? P.title : "";
    },
  };
}
function macBase(cls = "os-dark") {
  const s = stageScene(cls);
  desktop(s.world);
  return s;
}

// ================================================================ macOS guide
function mTitle() { return titleCard(GM.title, GM.titleSub, 3.0, 41); }

function mFinder() {
  const { el, world, hud } = macBase();
  const f = macFinder(world, 1.0);
  const cap = stepCap(hud, 1, GM.steps[0]);
  let cur;
  return {
    el, dur: 3.8,
    layout() { const [x, y] = centerOf(f.app.querySelector(".nm span")); cur = new Cursor(world, [[0, 1150, 820], [0.4, 1150, 820], [0.95, x - 40, y], [3.8, x - 40, y]], [1.0, 1.16]); },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.3, [960, 540, 1]], [0.9, [820, 340, 1.5]], [3.8, [820, 340, 1.5]]]);
      cur.frame(t); f.frame(t);
      cap.frame(t, 0.3, 3.9);
    },
  };
}

function mBlocked() {
  const { el, world, hud } = macBase();
  const f = macFinder(world, 0);
  const a = gkAlert(world, { title: GM.gk1.title, body: GM.gk1.body, buttons: [[GM.gk1.trash, "blue"], [GM.gk1.done]] });
  box(a, 710, 200);
  const cap = stepCap(hud, 2, GM.steps[1]);
  let cur, ring;
  return {
    el, dur: 3.6,
    layout() {
      const [x, y] = centerOf(a.btn(1));
      cur = new Cursor(world, [[0, 1250, 860], [0.6, 1250, 860], [1.4, x + 40, y], [3.6, x + 40, y]], [1.9]);
      ring = ringAround(world, a.btn(1), 6); ring.place();
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1.05]], [0.6, [960, 480, 1.32]], [3.6, [960, 480, 1.32]]]);
      f.frame(t);
      const k = prog(t, 0.05, 0.3, E.out) * (1 - prog(t, 2.05, 2.25, E.in));
      vis(a, k); a.style.transform = `scale(${0.94 + 0.06 * k})`;
      a.btn(1).classList.toggle("press", t >= 1.87 && t < 2.02);
      ring.frame(t, 1.2, 1.95);
      cur.frame(t);
      cap.frame(t, 0.3, 3.7);
    },
  };
}

function mSettings() {
  const { el, world, hud } = macBase();
  const s = settingsWin(world);
  const cap = stepCap(hud, 3, GM.steps[2]);
  let cur, ring;
  return {
    el, dur: 4.4,
    layout() {
      s.show(0);
      const [x, y] = centerOf(s.privacyItem);
      cur = new Cursor(world, [[0, 1300, 700], [0.6, 1300, 700], [1.45, x - 60, y], [2.4, x - 60, y], [3.2, 1000, 640], [4.4, 1000, 640]], [1.7]);
      ring = ringAround(world, s.privacyItem, 4); ring.place();
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.5, [960, 540, 1]], [1.2, [700, 700, 1.4]], [2.1, [700, 700, 1.4]], [2.8, [960, 540, 1.08]], [4.4, [960, 540, 1.08]]]);
      const k = prog(t, 0, 0.35, E.out);
      vis(s.el, k); s.el.style.transform = `scale(${0.96 + 0.04 * k})`;
      s.show(prog(t, 1.75, 1.95, E.io));
      ring.frame(t, 1.0, 1.7);
      cur.frame(t);
      cap.frame(t, 0.3, 4.5);
    },
  };
}

function mOpenAnyway() {
  const { el, world, hud } = macBase();
  const s = settingsWin(world);
  const cap = stepCap(hud, 4, GM.steps[3]);
  let cur, ring, scroll = 600;
  return {
    el, dur: 4.8,
    layout() {
      s.show(1, 0);
      scroll = Math.max(0, rectOf(s.blocked).top - 440);
      s.show(1, scroll);
      const [x, y] = centerOf(s.open);
      ring = ringAround(world, s.open, 6); ring.place();
      cur = new Cursor(world, [[0, 1000, 640], [0.3, 1000, 640], [1.7, 1000, 600], [2.5, x, y + 4], [4.8, x, y + 4]], [2.8]);
      this.focus = [Math.min(x - 260, 1400), y + 60];
    },
    frame(t) {
      const [fx, fy] = this.focus;
      camera(world, t, [[0, [960, 540, 1.08]], [1.6, [960, 540, 1.08]], [2.3, [fx, fy, 1.5]], [4.8, [fx, fy, 1.5]]]);
      s.show(1, scroll * prog(t, 0.35, 1.6, E.io));
      s.open.classList.toggle("press", t >= 2.77 && t < 2.95);
      ring.frame(t, 1.75, 2.85);
      // the ring is placed at the scrolled position; keep it hidden while scrolling
      cur.frame(t);
      cap.frame(t, 0.3, 4.9);
    },
  };
}

function mConfirm() {
  const { el, world, hud } = macBase();
  const s = settingsWin(world);
  const a = gkAlert(world, { title: GM.gk2.title, body: GM.gk2.body, buttons: [[GM.gk1.trash, "blue"], [GM.gk2.open], [GM.gk1.done]] });
  box(a, 710, 140);
  const cap = stepCap(hud, 5, GM.steps[4]);
  let cur, ring;
  return {
    el, dur: 3.6,
    layout() {
      s.show(1, 0); s.show(1, Math.max(0, rectOf(s.blocked).top - 440));
      const [x, y] = centerOf(a.btn(1));
      cur = new Cursor(world, [[0, 1250, 850], [0.5, 1250, 850], [1.4, x + 50, y], [3.6, x + 50, y]], [1.9]);
      ring = ringAround(world, a.btn(1), 6); ring.place();
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1.05]], [0.6, [960, 500, 1.25]], [3.6, [960, 500, 1.25]]]);
      const k = prog(t, 0.05, 0.3, E.out) * (1 - prog(t, 2.05, 2.25, E.in));
      vis(a, k); a.style.transform = `scale(${0.94 + 0.06 * k})`;
      a.btn(1).classList.toggle("press", t >= 1.87 && t < 2.02);
      ring.frame(t, 1.2, 1.95);
      cur.frame(t);
      cap.frame(t, 0.3, 3.7);
    },
  };
}

function mAuth() {
  const { el, world, hud } = macBase();
  const s = settingsWin(world);
  const A = GM.auth;
  const d = h("div", "gk abs");
  d.style.width = "460px"; d.style.borderRadius = "40px";
  d.innerHTML = `<div class="gi" style="width:110px;height:100px">${AUTH_ICON}</div><b>${esc(A.title)}</b><p>${esc(A.body)}</p>
    <div class="field">${esc(A.user)}</div><div class="field pw ph">${esc(A.pw)}</div><div class="gb"><span class="ok">${esc(A.ok)}</span><span>${esc(A.cancel)}</span></div>`;
  box(d, 730, 170);
  world.append(d);
  const pw = d.querySelector(".pw"), ok = d.querySelector(".ok");
  const cap = stepCap(hud, 6, GM.steps[5]);
  let cur;
  return {
    el, dur: 4.4,
    layout() {
      s.show(1, 0); s.show(1, Math.max(0, rectOf(s.blocked).top - 440));
      const [px, py] = centerOf(pw), [ox, oy] = centerOf(ok);
      cur = new Cursor(world, [[0, 1250, 900], [0.4, 1250, 900], [0.9, px + 120, py], [1.1, px + 120, py], [2.5, ox + 60, oy], [4.4, ox + 60, oy]], [1.0, 2.8]);
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1.05]], [0.6, [960, 520, 1.25]], [4.4, [960, 520, 1.25]]]);
      const k = prog(t, 0.05, 0.3, E.out) * (1 - prog(t, 2.95, 3.15, E.in));
      vis(d, k); d.style.transform = `scale(${0.94 + 0.06 * k})`;
      const n = Math.round(clamp((t - 1.2) / 0.8) * 10);
      pw.className = "field pw" + (n ? "" : " ph") + (t >= 1.0 && t < 2.8 ? " focus" : "");
      pw.textContent = n ? "•".repeat(n) : A.pw;
      ok.className = "ok" + (n >= 10 ? " blue" : "") + (t >= 2.77 && t < 2.92 ? " press" : "");
      cur.frame(t);
      cap.frame(t, 0.3, 4.5);
    },
  };
}

function mReady() {
  const { el, world, hud } = macBase();
  const home = macWin(world, { x: 470, y: 150, w: 980, h: 600, title: "Namelia", cls: "nm-win" });
  home.body.innerHTML = `<div class="nm-pad">
    <div class="n-head"><img src="${APP_ICON}"><div><div class="n-title">Namelia</div><div class="n-cap">画像・動画・書類・音声に、完全ローカルで名前を付ける</div></div><div class="n-status"><i></i>監視中 · d1-2B</div></div>
    <div class="n-card"><div class="n-row"><span class="spark">✦</span><div><h4>まずは、散らかったフォルダから</h4>
      <p>「IMG_1234」「スクリーンショット…」などのファイルを一覧で提案します。チェックした分だけ変更され、いつでも履歴から戻せます。ここにファイルやフォルダをドロップしても始められます。</p></div></div>
      <div class="n-buttons"><span class="btn lg pri">✧ フォルダを整理してみる…</span><span class="btn lg">ファイルを選ぶ…</span></div></div>
    <div class="n-section"><h5><span>⟲ 最近の変更</span><span class="link">すべて見る →</span></h5><p class="dir" style="font-size:15px">まだ変更の履歴はありません。フォルダ整理や自動命名を使うとここに表示されます。</p></div></div>`;
  const icon = world.querySelector(".mb-namelia");
  const ring = ringAround(world, icon, 7);
  const burst = new Burst(world, 960, 300, 0.6, 18, 13);
  const cap = stepCap(hud, 0, GM.done);
  return {
    el, dur: 4.2,
    layout() { ring.place(); },
    frame(t) {
      camera(world, t, [[0, [960, 500, 1.04]], [4.2, [980, 500, 1.08]]]);
      const k = prog(t, 0.15, 0.5, E.out);
      vis(home.el, k); home.el.style.transform = `scale(${0.95 + 0.05 * k})`;
      ring.frame(t, 1.3);
      burst.frame(t);
      cap.frame(t, 0.6, 4.3);
    },
  };
}

const MAC_GUIDE = [mTitle, mFinder, mBlocked, mSettings, mOpenAnyway, mConfirm, mAuth, mReady];

// ================================================================ Windows pieces
const SHIELD = `<svg class="shield" viewBox="0 0 22 24"><path d="M11 1l9 3.5v7c0 5.5-3.8 9.6-9 11.5C5.8 21.1 2 17 2 11.5v-7z" fill="#1f6fd1"/><path d="M11 1l9 3.5v7c0 5.5-3.8 9.6-9 11.5z" fill="#4c9bf0"/></svg>`;
function winBase() {
  const s = stageScene("win");
  s.world.append(h("div", "wallpaper"));
  const tb = h("div", "taskbar");
  tb.innerHTML = `<span class="tb-chev">⌃</span>
    <svg class="tb-ico" viewBox="0 0 24 20"><path d="M12 17l2.3-2.6a3.2 3.2 0 0 0-4.6 0zM6.6 11.3l1.7 1.8a5.3 5.3 0 0 1 7.4 0l1.7-1.8a7.8 7.8 0 0 0-10.8 0zM3 7.7l1.7 1.8a10.4 10.4 0 0 1 14.6 0L21 7.7a12.9 12.9 0 0 0-18 0z" fill="#fff"/></svg>
    <svg class="tb-ico" viewBox="0 0 24 20"><path d="M3 7h4l5-4v14l-5-4H3z" fill="#fff"/><path d="M15 6a5 5 0 0 1 0 8M17.5 3.5a8.5 8.5 0 0 1 0 13" stroke="#fff" stroke-width="1.6" fill="none"/></svg>
    <svg class="tb-ico" viewBox="0 0 30 16"><rect x="1" y="2" width="24" height="12" rx="3" fill="none" stroke="#fff" stroke-width="1.4"/><rect x="3" y="4" width="16" height="8" rx="1.5" fill="#fff"/><rect x="26" y="6" width="2" height="4" fill="#fff"/></svg>
    <span class="tb-clock">${GW.clock[0]}<br>${GW.clock[1]}</span>`;
  s.world.append(tb);
  s.chev = tb.querySelector(".tb-chev");
  return s;
}
function explorer(world) {
  const el = h("div", "w-win");
  box(el, 230, 110, 1460, 780);
  el.innerHTML = `<div class="w-title"><span style="background:#2b2b2b;padding:8px 18px;border-radius:8px 8px 0 0">📁 ${esc(GW.crumbs[1])}</span><span class="w-ctrl"><span>—</span><span>▢</span><span>✕</span></span></div>
    <div class="w-addr"><span style="color:#9a9a9a">←  →  ↑  ⟳</span><div class="w-crumbs">› ${GW.crumbs.map(esc).join("  ›  ")}  ›</div><div class="w-find">${esc(GW.crumbs[1])}の検索</div></div>
    <div class="w-nav">${GW.nav.map((n, i) => `<div class="${i === 3 ? "on" : ""}"><i></i>${esc(n)}</div>`).join("")}</div>
    <div class="w-list"><div class="w-cols">${GW.cols.map((c, i) => `<span${i === 3 ? ' style="text-align:right"' : ""}>${esc(c)}</span>`).join("")}</div></div>`;
  const list = el.querySelector(".w-list");
  const rows = GW.rows.map(([kind, name, date, type, size]) => {
    const r = h("div", "w-row");
    r.innerHTML = `<span class="nm"><span class="w-fi ${kind}">${kind === "exe" ? `<img src="${APP_ICON}">` : ""}</span>${esc(name)}</span><span class="g">${esc(date)}</span><span class="g">${esc(type)}</span><span class="r">${esc(size)}</span>`;
    list.append(r);
    return r;
  });
  world.append(el);
  return { el, exe: rows[3] };
}
function smartscreen(world) {
  const S = GW.ss;
  const el = h("div", "smart abs");
  el.innerHTML = `<span class="x">✕</span><h2>${esc(S.title)}</h2><p>${esc(S.body)}</p><a class="more">${esc(S.more)}</a>
    <div class="kv"><div><b>${esc(S.app)}</b>Namelia.exe</div><div><b>${esc(S.pub)}</b>${esc(S.pubv)}</div></div>
    <div class="bt"><span class="run">${esc(S.run)}</span><span>${esc(S.dont)}</span></div>`;
  box(el, 535, 120);
  world.append(el);
  const more = el.querySelector(".more"), kv = el.querySelector(".kv"), run = el.querySelector(".run");
  return { el, more, run, stage(details) { vis(more, details ? 0 : 1); vis(kv, details ? 1 : 0); vis(run, details ? 1 : 0); } };
}
function security(world, navOn) {
  const C = GW.sec;
  const el = h("div", "w-win sec");
  box(el, 170, 80, 1580, 920);
  el.innerHTML = `<div class="w-title">${SHIELD}<span>${esc(C.app)}</span><span class="w-ctrl"><span>—</span><span>▢</span><span>✕</span></span></div>
    <div class="sec-nav"><div style="color:#9a9a9a">←</div><div style="color:#9a9a9a">≡</div>${C.nav.map((n, i) => `<div class="${i === navOn ? "on" : ""}"><i></i>${esc(n)}</div>`).join("")}</div>
    <div class="sec-main"></div><div class="sec-side">${C.side.map(([a, b]) => `<div>${esc(a)}<span>${esc(b)}</span></div>`).join("")}</div>`;
  world.append(el);
  return { el, main: el.querySelector(".sec-main") };
}

// ================================================================ Windows guide
function wTitle() { return titleCard(GW.title, GW.titleSub, 3.0, 51); }
function wPart2() { return titleCard(GW.part2, GW.part2Sub, 3.0, 61); }
function wDone() { return titleCard(GW.done[0], GW.done[1], 3.2, 71); }

function wExplorer() {
  const { el, world, hud } = winBase();
  const ex = explorer(world);
  const cap = stepCap(hud, 1, GW.steps[0]);
  let cur;
  return {
    el, dur: 3.8,
    layout() { const r = rectOf(ex.exe); cur = new Cursor(world, [[0, 1250, 850], [0.4, 1250, 850], [1.0, r.left + 150, r.top + r.height / 2], [3.8, r.left + 150, r.top + r.height / 2]], [1.1, 1.26]); },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.3, [960, 540, 1]], [0.9, [800, 380, 1.45]], [3.8, [800, 380, 1.45]]]);
      ex.exe.classList.toggle("sel", t >= 1.1);
      cur.frame(t);
      cap.frame(t, 0.3, 3.9);
    },
  };
}

function wSmart(details) {
  const { el, world, hud } = winBase();
  const ex = explorer(world); ex.exe.classList.add("sel");
  const ss = smartscreen(world);
  const cap = stepCap(hud, details ? 3 : 2, GW.steps[details ? 2 : 1]);
  let cur, ring;
  return {
    el, dur: 3.4,
    layout() {
      ss.stage(details);
      const target = details ? ss.run : ss.more;
      const [x, y] = centerOf(target);
      cur = new Cursor(world, [[0, 1300, 860], [0.5, 1300, 860], [1.4, x + 10, y + 4], [3.4, x + 10, y + 4]], [1.9]);
      ring = ringAround(world, target, 8); ring.place();
    },
    frame(t) {
      camera(world, t, [[0, [960, 520, 1.1]], [3.4, [960, 520, 1.16]]]);
      const k = details ? 1 : prog(t, 0, 0.25, E.out);
      vis(ss.el, k);
      ss.run.classList.toggle("press", details && t >= 1.87 && t < 2.02);
      ring.frame(t, 1.2, 1.95);
      cur.frame(t);
      cap.frame(t, 0.3, 3.5);
    },
  };
}

function wTray() {
  const { el, world, hud, chev } = winBase();
  const fly = h("div", "flyout abs");
  fly.innerHTML = `<span><i></i></span><span><i></i></span><span><img src="${APP_ICON}"></span><span><i></i></span><span><i></i></span><span><i></i></span>`;
  world.append(fly);
  const nm = fly.querySelector("img");
  const cap = stepCap(hud, 4, GW.steps[3]);
  let cur, ring;
  return {
    el, dur: 3.8,
    layout() {
      const c = rectOf(chev);
      box(fly, c.left - 90, c.top - 140);
      ring = ringAround(world, nm, 8); ring.place();
      const [cx, cy] = centerOf(chev);
      cur = new Cursor(world, [[0, 1500, 700], [0.4, 1500, 700], [0.95, cx, cy], [2.2, cx, cy], [2.9, cx + 40, cy - 160], [3.8, cx + 40, cy - 160]], [1.05]);
      this.f = [cx - 120, cy - 120];
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.4, [960, 540, 1]], [1.1, [this.f[0], this.f[1], 2.2]], [3.8, [this.f[0], this.f[1], 2.2]]]);
      chev.classList.toggle("on", t >= 1.05);
      const k = prog(t, 1.1, 1.3, E.out);
      vis(fly, k); fly.style.transform = `translateY(${(1 - k) * 12}px)`;
      ring.frame(t, 1.5);
      cur.frame(t);
      cap.frame(t, 0.3, 3.9);
    },
  };
}

function wToast() {
  const { el, world, hud } = winBase();
  const T = GW.toast;
  const to = h("div", "toast abs");
  to.innerHTML = `<div class="ap">${SHIELD}${esc(T.app)}<span style="margin-left:auto;color:#aaa">…  ✕</span></div><h4>${esc(T.title)}</h4><p>${esc(T.body)}</p><div class="cl">${esc(T.close)}</div>`;
  box(to, 1290, 560);
  world.append(to);
  const cap = stepCap(hud, 5, GW.steps[4]);
  let cur;
  return {
    el, dur: 3.4,
    layout() { const r = rectOf(to.querySelector("p")); cur = new Cursor(world, [[0, 900, 600], [0.6, 900, 600], [1.6, r.left + 200, r.top + 20], [3.4, r.left + 200, r.top + 20]], [2.0]); },
    frame(t) {
      camera(world, t, [[0, [1300, 700, 1.4]], [3.4, [1350, 700, 1.5]]]);
      const k = prog(t, 0.2, 0.55, E.out);
      vis(to, k); to.style.transform = `translateX(${(1 - k) * 80}px)`;
      cur.frame(t);
      cap.frame(t, 0.3, 3.5);
    },
  };
}

function wHistory() {
  const { el, world, hud } = winBase();
  const s = security(world, 8);
  const Hh = GW.hist;
  s.main.innerHTML = `<h1>${esc(Hh.title)}</h1><div class="d">${esc(Hh.desc)}</div>
    <div style="display:flex;justify-content:space-between;align-items:center;margin-top:22px;font-size:15px"><span>${esc(Hh.recent)}</span><span class="sec-btn">${esc(Hh.filter)} ⌄</span></div>
    <div class="sec-card"><div class="hd">${SHIELD}<div>${esc(Hh.item)}<small>${esc(Hh.date)}</small></div><span style="margin-left:auto;color:#c8c8c8">⌃</span></div>
      <div class="info"><div style="font-weight:600;margin-bottom:4px">${esc(Hh.details)}</div>${Hh.kv.map(([a, b]) => `<div><b>${esc(a)}</b>${esc(b)}</div>`).join("")}</div>
      <div class="note">${esc(Hh.note)}</div><a class="sec-link">${esc(Hh.link)}</a>
      <div style="display:flex;justify-content:flex-end;margin-top:6px"><span class="sec-btn allow">${esc(Hh.allow)}</span></div></div>
    <div class="sec-card"><div class="hd">${SHIELD}<div>${esc(Hh.older)}<small>${esc(Hh.olderDate)}</small></div><span style="margin-left:auto;color:#c8c8c8">⌄</span></div></div>`;
  const allow = s.main.querySelector(".allow");
  const cap = stepCap(hud, 6, GW.steps[5]);
  let cur, ring;
  return {
    el, dur: 4.2,
    layout() {
      const [x, y] = centerOf(allow);
      ring = ringAround(world, allow, 7); ring.place();
      cur = new Cursor(world, [[0, 1300, 900], [0.6, 1300, 900], [1.8, x + 10, y + 4], [4.2, x + 10, y + 4]], [2.4]);
      this.f = [x - 380, y - 120];
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.5, [960, 540, 1]], [1.3, [this.f[0], this.f[1], 1.45]], [4.2, [this.f[0], this.f[1], 1.45]]]);
      vis(s.el, prog(t, 0, 0.3, E.out));
      allow.classList.toggle("press", t >= 2.37 && t < 2.55);
      ring.frame(t, 1.5, 2.45);
      cur.frame(t);
      cap.frame(t, 0.3, 4.3);
    },
  };
}

function wRansomware() {
  const { el, world, hud } = winBase();
  const s = security(world, 1);
  const R = GW.rw;
  s.main.innerHTML = `<h1>${esc(R.crumbs[0])}  ›  ${esc(R.crumbs[1])}</h1><div class="d">${esc(R.desc)}</div>
    <div class="sec-card"><div class="hd">${esc(R.cfa)}</div><div class="note">${esc(R.cfaDesc)}</div><div class="toggle"><i></i>${esc(R.on)}</div>
      ${R.links.map((l, i) => `<a class="sec-link${i === 2 ? " target" : ""}">${esc(l)}</a>`).join("")}</div>`;
  const target = s.main.querySelector(".target");
  const cap = stepCap(hud, 0, GW.steps[6]);
  let cur, ring;
  return {
    el, dur: 3.8,
    layout() {
      const [x, y] = centerOf(target);
      ring = ringAround(world, target, 7); ring.place();
      cur = new Cursor(world, [[0, 1300, 880], [0.5, 1300, 880], [1.7, x, y + 4], [3.8, x, y + 4]], [2.4]);
      this.f = [x + 60, y - 100];
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.4, [960, 540, 1]], [1.2, [this.f[0], this.f[1], 1.4]], [3.8, [this.f[0], this.f[1], 1.4]]]);
      ring.frame(t, 1.4);
      cur.frame(t);
      cap.frame(t, 0.3, 3.9);
    },
  };
}

function wAllowList() {
  const { el, world, hud } = winBase();
  const s = security(world, 1);
  const A = GW.al;
  s.main.innerHTML = `<h1>${esc(A.title)}</h1><div class="d">${esc(A.desc)}</div>
    <div style="margin-top:22px"><span class="sec-btn add">＋  ${esc(A.add)}</span></div><div class="allowed" style="visibility:hidden"><span class="w-fi exe"><img src="${APP_ICON}"></span><div>Namelia.exe<small>${esc(A.path)}</small></div></div>`;
  const add = s.main.querySelector(".add"), allowed = s.main.querySelector(".allowed");
  const menu = h("div", "menu-w abs", A.menu.map((m) => `<div>${esc(m)}</div>`).join(""));
  const panel = h("div", "panel-w abs", `<h3>${esc(A.recentTitle)}</h3><div class="it"><span class="w-fi exe"><img src="${APP_ICON}"></span><div>Namelia.exe<small>${esc(A.path)}</small></div><span class="plus">＋</span></div>`);
  world.append(menu, panel);
  const recent = menu.firstChild, plus = panel.querySelector(".plus");
  const cap = stepCap(hud, 0, GW.steps[7]);
  let cur;
  return {
    el, dur: 4.8,
    layout() {
      const b = rectOf(add);
      box(menu, b.left, b.bottom + 6);
      box(panel, 580, 300);
      const [ax, ay] = centerOf(add), [mx, my] = centerOf(recent), [px, py] = centerOf(plus);
      cur = new Cursor(world, [[0, 1250, 850], [0.3, 1250, 850], [0.85, ax, ay], [1.0, ax, ay], [1.4, mx, my], [1.6, mx, my], [2.4, px, py], [2.8, px, py], [3.4, ax + 120, ay + 160], [4.8, ax + 120, ay + 160]], [0.95, 1.65, 2.65]);
      this.f = [ax + 260, ay + 120];
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.3, [960, 540, 1]], [0.85, [this.f[0], this.f[1], 1.35]], [4.8, [this.f[0], this.f[1], 1.35]]]);
      add.classList.toggle("press", t >= 0.92 && t < 1.08);
      vis(menu, t >= 1.0 && t < 1.7 ? 1 : 0);
      recent.classList.toggle("hov", t >= 1.4);
      vis(panel, prog(t, 1.75, 1.95, E.out) * (1 - prog(t, 2.8, 2.95, E.in)));
      plus.classList.toggle("press", t >= 2.62 && t < 2.8);
      vis(allowed, prog(t, 3.0, 3.3, E.out));
      cur.frame(t);
      cap.frame(t, 0.3, 4.9);
    },
  };
}

const WIN_GUIDE = [wTitle, wExplorer, () => wSmart(false), () => wSmart(true), wTray, wPart2, wToast, wHistory, wRansomware, wAllowList, wDone];
