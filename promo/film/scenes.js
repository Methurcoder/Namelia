// The nine scenes. Each returns { el, dur, frame(t) } and optionally layout() (run once fonts are ready).
// Coordinates are in the 1920×1080 desktop; the camera zooms into it.
const MAG = `<svg viewBox="0 0 24 24" width="30" height="30"><circle cx="10" cy="10" r="6.5" fill="none" stroke="#c8102e" stroke-width="2.6"/><path d="M15 15l6 6" stroke="#c8102e" stroke-width="2.8" stroke-linecap="round"/></svg>`;
const FOLD_BTN = `<svg viewBox="0 0 24 20" width="22" height="18"><path d="M2 4a2 2 0 0 1 2-2h5l2 2h9a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2z" fill="none" stroke="#6e6e73" stroke-width="1.8"/></svg>`;
const DESK_X = 1800;

function stageScene(cls = "") {
  const el = h("div", "scene " + cls);
  const world = h("div", "world");
  const hud = h("div", "hud");
  el.append(world, hud);
  document.getElementById("stage").append(el);
  return { el, world, hud };
}
/** The icons on the right edge of the desktop; `named` = the screenshot from scene 1 already renamed. */
function deskIcons(world, named) {
  deskIcon(world, "folder", L.s1.folder, DESK_X, 60);
  deskIcon(world, "board", L.s1.note, DESK_X, 224);
  if (named) deskIcon(world, "booking", L.s1.new, DESK_X, 410);
}

// ================================================================ 0. hook
function sceneHook() {
  const { el, world } = stageScene("dark");
  world.append(h("div", "glow"));
  const drift = new Drift(world, 26, 11);
  const icon = h("img", "hook-icon");
  icon.src = APP_ICON; icon.style.top = "330px";
  const pre = h("div", "hook-line", esc(L.hook.prefix));
  const slot = h("div", "hook-slot");
  const words = L.hook.words.map((w) => { const s = h("div", "hook-word", esc(w)); slot.append(s); return s; });
  pre.style.top = slot.style.top = "590px";
  world.append(icon, pre, slot);
  const T = [0.3, 0.95, 1.6, 2.25];
  return {
    el, dur: 3.4,
    layout() {
      const pw = pre.offsetWidth, mw = Math.max(...words.map((w) => w.offsetWidth));
      const left = (W - pw - mw) / 2;
      pre.style.left = left + "px"; slot.style.left = left + pw + "px";
    },
    frame(t) {
      drift.frame(t + 3);
      const k = prog(t, 0, 0.5, E.out);
      vis(icon, k); icon.style.transform = `translateY(${(1 - k) * 24}px) scale(${0.9 + 0.1 * k})`;
      vis(pre, prog(t, 0.1, 0.45, E.out));
      words.forEach((w, i) => {
        const a = T[i], b = T[i + 1] ?? 99;
        const kin = prog(t, a, a + 0.3, E.out), kout = prog(t, b - 0.06, b + 0.18, E.in);
        vis(w, kin * (1 - kout));
        w.style.transform = `translateY(${(1 - kin) * 34 - kout * 34}px)`;
        w.style.filter = `blur(${(1 - kin) * 12 + kout * 12}px)`;
      });
    },
  };
}

// ================================================================ 1. a screenshot gets named
function sceneScreenshot() {
  const { el, world, hud } = stageScene();
  desktop(world);
  const br = h("div", "mac-win browser");
  box(br, 150, 96, 1180, 800);
  br.innerHTML = `<div class="b-bar"><span class="lights" style="margin:0"><i></i><i></i><i></i></span><div class="b-url">${L.page.url}</div></div>
    <div class="page"><div class="p-head">${L.page.brand}</div><div class="p-card"><div class="p-ok">✓</div><div class="p-done">${L.page.done}</div>
    <div class="p-route">${L.page.route}</div><div class="p-meta">${L.page.date}<br>${L.page.time}<br>${L.page.seat}</div>
    <div class="p-no">${L.page.no} · ${L.page.mail}</div></div></div>`;
  world.append(br);
  deskIcons(world, false);
  const shot = deskIcon(world, "booking", "", DESK_X, 410);
  const name = swapName(L.s1.old, L.s1.new, "wrap");
  shot.label.append(name);

  const sel = h("div", "shot-sel abs"), dim = h("div", "shot-dim abs");
  const flash = h("div", "flash abs"), float = h("div", "float-shot abs", artSVG("booking"));
  world.append(sel, dim, flash, float);
  const A = [285, 255], B = [1195, 712];
  const cur = new Cursor(world, [[0, 900, 860], [0.5, 900, 860], [0.95, ...A], [1.02, ...A], [1.6, ...B], [1.75, ...B], [2.7, 1260, 770], [6.4, 1260, 770]], [], [[0.55, 1.72]]);
  const burst = new Burst(world, DESK_X, 540, 3.9, 16, 3);
  const k = keys(hud, ["⌘", "⇧", "4"]);
  const cap = caption(hud, L.s1.cap);
  return {
    el, dur: 6.4,
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [2.95, [960, 540, 1]], [3.6, [1800, 470, 2.15]], [5.8, [1800, 470, 2.15]], [6.4, [1700, 500, 1.9]]]);
      const [x, y] = cur.frame(t);
      const dragging = t >= 1.0 && t < 1.68;
      vis(sel, dragging ? 1 : 0); vis(dim, dragging ? 1 : 0);
      if (dragging) {
        box(sel, A[0], A[1], x - A[0], y - A[1]);
        box(dim, x + 18, y + 14); dim.textContent = `${Math.round(x - A[0])} × ${Math.round(y - A[1])}`;
      }
      vis(flash, 0.8 * (1 - prog(t, 1.68, 1.95, E.out)) * (t >= 1.68 ? 1 : 0));
      const fx = t < 2.7 ? lerp(1950, 1636, prog(t, 1.85, 2.2, E.out)) : lerp(1636, 1950, prog(t, 2.7, 2.95, E.in));
      box(float, fx, 880); vis(float, t > 1.85 && t < 2.95 ? 1 : 0);
      const ap = prog(t, 2.9, 3.2, E.back);
      vis(shot.el, prog(t, 2.9, 3.05, E.lin)); shot.el.style.transform = `scale(${0.55 + 0.45 * ap})`;
      name.frame(t, 3.9);
      burst.frame(t);
      k.frame(t, 0.3, 1.6);
      cap.frame(t, 4.15, 6.3);
    },
  };
}

// ================================================================ 2. downloads get named
function sceneDownloads() {
  const { el, world, hud } = stageScene();
  desktop(world);
  const f = finderWin(world, { x: 240, y: 130, w: 1440, h: 780, title: L.mac.downloads, sel: 4 });
  f.content.innerHTML = `<div class="f-cols"><span>${L.mac.cols[0]}</span><span>${L.mac.cols[1]}</span><span style="text-align:right">${L.mac.cols[2]}</span></div><div class="rows"></div>`;
  const rowsEl = f.content.querySelector(".rows");
  const kinds = ["pdf", "pdf", "docx"];
  const mk = (kind, nameEl, date, size) => {
    const r = h("div", "f-row");
    const nm = h("span", "nm"); nm.append(thumb(kind, 26), nameEl);
    r.append(nm, h("span", "dt", esc(date)), h("span", "sz", esc(size)));
    return r;
  };
  const fresh = L.s2.rows.map(([a, b, size], i) => {
    const sw = swapName(a, b);
    return { r: mk(kinds[i], sw, `${L.mac.today}10:2${4 + i}`, size), sw };
  });
  // newest on top
  [...fresh].reverse().forEach(({ r }) => rowsEl.append(r));
  L.s2.keep.forEach(([n, d, s]) => rowsEl.append(mk("zip", h("span", "", esc(n)), d, s)));
  const appear = [0.25, 0.6, 0.95], rename = [1.05, 1.45, 1.85];
  const rowY = (i) => 130 + 64 + 34 + 46 * (2 - i) + 23; // fresh[i] sits at index 2-i once all three are in
  const bursts = fresh.map((_, i) => new Burst(world, 760, rowY(i), rename[i], 10, 20 + i, 0.8));
  const cap = caption(hud, L.s2.cap);
  return {
    el, dur: 4.8,
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.85, [960, 540, 1]], [1.4, [830, 330, 1.75]], [4.25, [830, 330, 1.75]], [4.8, [960, 520, 1.2]]]);
      fresh.forEach(({ r, sw }, i) => {
        const k = prog(t, appear[i], appear[i] + 0.28, E.out);
        r.style.height = 46 * k + "px"; r.style.opacity = k; r.style.overflow = "hidden";
        r.style.background = `rgba(10, 98, 214, ${0.12 * (1 - prog(t, appear[i] + 0.3, appear[i] + 1.2))})`;
        sw.frame(t, rename[i]);
      });
      bursts.forEach((b) => b.frame(t));
      cap.frame(t, 1.5, 4.7);
    },
  };
}

// ================================================================ 3. tidy a folder
function sceneTidy() {
  const { el, world, hud } = stageScene();
  desktop(world);
  deskIcons(world, true);
  const home = macWin(world, { x: 300, y: 150, w: 980, h: 600, title: "Namelia", cls: "nm-win" });
  const recent = [[L.s1.old, L.s1.new, "~/Desktop"], [L.s2.rows[0][0], L.s2.rows[0][1], "~/Downloads"]];
  home.body.innerHTML = `<div class="nm-pad">
    <div class="n-head"><img src="${APP_ICON}"><div><div class="n-title">Namelia</div><div class="n-cap">画像・動画・書類・音声に、完全ローカルで名前を付ける</div></div><div class="n-status"><i></i>監視中 · d1-2B</div></div>
    <div class="n-card drop"><div class="n-row"><span class="spark">✦</span><div><h4>まずは、散らかったフォルダから</h4>
      <p>「IMG_1234」「スクリーンショット…」などのファイルを一覧で提案します。チェックした分だけ変更され、いつでも履歴から戻せます。ここにファイルやフォルダをドロップしても始められます。</p></div></div>
      <div class="n-buttons"><span class="btn lg pri">✧ フォルダを整理してみる…</span><span class="btn lg">ファイルを選ぶ…</span></div></div>
    <div class="n-section"><h5><span>⟲ 最近の変更</span><span class="link">すべて見る →</span></h5>
      ${recent.map(([a, b, d]) => `<div class="n-recent"><span class="pencil">✎</span><div style="flex:1;min-width:0"><div class="ellip"><span class="strike">${esc(a)}</span> → <b>${esc(b)}</b></div><div class="dir">${d}</div></div><span class="btn sm">元に戻す</span></div>`).join("")}
    </div></div>`;
  const card = home.body.querySelector(".n-card");

  const tidy = macWin(world, { x: 250, y: 76, w: 1420, h: 910, title: `「${L.s3.folder}」を整理 — 6件` });
  tidy.body.innerHTML = `<div class="t-top"><span>変更前と提案名を確認して、変えたいものだけチェックしてください。</span><span class="count"></span><span class="link">すべて選択</span><span class="link">すべて解除</span></div>
    <div class="t-banner"><span style="color:#2ead6b;font-size:20px">✔</span><span class="grow" style="flex:1">5件の名前を変更しました。履歴からいつでも元に戻せます。</span><span class="btn sm">変更の履歴を見る</span></div>
    <div class="t-list"></div><div class="t-foot"></div>`;
  const list = tidy.body.querySelector(".t-list"), count = tidy.body.querySelector(".count");
  const banner = tidy.body.querySelector(".t-banner"), foot = tidy.body.querySelector(".t-foot");
  const rows = L.s3.rows.map(([a, b, kind]) => {
    const r = h("div", "t-row");
    const cb = h("span", "cb", "✓");
    const names = h("div", "t-names", `<div class="t-old">${esc(a)}</div><div class="t-new"></div>`);
    const more = h("span", "btn sm", "⌄ 候補を変更");
    r.append(cb, thumb(kind, 58), names, more);
    list.append(r);
    return { r, cb, old: names.firstChild, nw: names.lastChild, more, a, b };
  });
  const ready = rows.map((_, i) => 2.45 + i * 0.3);
  const OFF = 4, UNCHECK = 4.45, APPLY = 5.15;
  const done = rows.map((_, i) => (i === OFF ? 99 : APPLY + 0.18 + i * 0.12));
  const ghost = h("div", "abs"); ghost.append(thumb("folder", 84)); world.append(ghost);
  const cur = new Cursor(world, [[0, 1250, 900], [0.25, 1250, 900], [0.9, DESK_X, 112], [1.05, DESK_X, 112], [1.95, 800, 400], [2.2, 800, 420],
    [3.9, 820, 560], [4.35, 299, 630], [4.6, 299, 630], [5.05, 1556, 949], [5.4, 1556, 949], [6.2, 1300, 760], [7, 1300, 760]], [1.0, UNCHECK, APPLY]);
  const bursts = rows.map((_, i) => new Burst(world, 470, 76 + 54 + 52 + 18 + i * 96 + 42 + 52, done[i], 7, 40 + i, 0.6));
  const cap = caption(hud, L.s3.cap);
  return {
    el, dur: 7.0,
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.2, [960, 540, 1]], [0.8, [1095, 470, 1.15]], [2.1, [1095, 470, 1.15]], [2.75, [930, 600, 1.26]], [4.0, [930, 600, 1.26]], [4.4, [800, 620, 1.36]],
        [4.75, [1080, 640, 1.32]], [5.6, [960, 560, 1.22]], [6.5, [960, 540, 1.08]]]);
      const [x, y] = cur.frame(t);
      // drag the folder from the desktop onto the drop zone
      const dragging = t >= 1.0 && t < 2.0;
      vis(ghost, dragging ? 0.75 : 0); box(ghost, x - 30, y - 20);
      const over = dragging && x > 330 && x < 1250 && y > 300 && y < 520;
      card.classList.toggle("target", over || (t >= 2.0 && t < 2.15));
      // tidy window
      const tw = prog(t, 2.12, 2.4, E.out);
      vis(tidy.el, tw); tidy.el.style.transform = `scale(${0.97 + 0.03 * tw})`;
      const analyzed = ready.filter((r) => t >= r).length;
      const offNow = t >= UNCHECK;
      let checked = 0;
      rows.forEach((q, i) => {
        const isDone = t >= done[i], on = !(i === OFF && offNow);
        if (on && !isDone) checked++;
        q.cb.style.display = isDone ? "none" : "";
        q.cb.className = "cb" + (on ? "" : " no");
        q.r.classList.toggle("off", !on && !isDone);
        q.old.classList.toggle("s", on && !isDone);
        if (isDone) { q.nw.className = "t-new ok"; q.nw.textContent = "✓ " + q.b; }
        else if (t >= ready[i]) { q.nw.className = "t-new"; q.nw.innerHTML = `<span class="arr">→</span>${esc(q.b)}`; }
        else { q.nw.className = "t-load"; q.nw.innerHTML = `<span class="spin" style="transform:rotate(${t * 360}deg)"></span>解析中…`; }
        q.more.style.visibility = t >= ready[i] && !isDone ? "visible" : "hidden";
      });
      count.textContent = `選択中: ${checked} / 6件`;
      const finished = t >= done[5] + 0.25;
      const bk = prog(t, done[5] + 0.25, done[5] + 0.55, E.out);
      banner.style.height = 52 * bk + "px";
      list.style.top = 52 + 52 * bk + "px";
      if (analyzed < 6) {
        foot.innerHTML = `<div class="bar"><b style="width:${(analyzed / 6) * 100}%"></b></div><span>${analyzed} / 6 件を解析</span><span class="grow"></span><span class="btn">キャンセル</span><span class="btn pri">${checked}件の名前を変更</span>`;
      } else if (!finished) {
        const press = t >= APPLY - 0.03 && t < APPLY + 0.12;
        foot.innerHTML = `<span>AI の候補から選ぶか、自分で入力できます。あとから「変更の履歴」で取り消せます。</span><span class="grow"></span><span class="btn">キャンセル</span><span class="btn pri${press ? " press" : ""}">${checked}件の名前を変更</span>`;
      } else {
        foot.innerHTML = `<span>AI の候補から選ぶか、自分で入力できます。あとから「変更の履歴」で取り消せます。</span><span class="grow"></span><span class="btn">閉じる</span>`;
      }
      bursts.forEach((b) => b.frame(t));
      cap.frame(t, 2.9, 6.9);
    },
  };
}

// ================================================================ 4. change the extension, change the format
function sceneConvert() {
  const { el, world, hud } = stageScene();
  desktop(world);
  const f = finderWin(world, { x: 330, y: 150, w: 1260, h: 720, title: L.mac.downloads, sel: 4 });
  const grid = h("div", "f-icons"); f.content.append(grid);
  const items = [["camellia", L.s4.base + ".HEIC"], ["zip", L.s4.others[0]], ["pdf", L.s4.others[1]], ["docx", L.s4.others[2]]];
  const cells = items.map(([kind, label]) => {
    const c = h("div", "f-icon"); const tb = thumb(kind, 130); const lab = h("div", "desk-label", esc(label));
    c.append(tb, lab); grid.append(c); return { c, tb, lab };
  });
  const me = cells[0];
  const spinner = h("div", "abs", `<span class="spin" style="width:34px;height:34px;border-width:4px;border-top-color:#c8102e"></span>`);
  const badge = h("div", "badge abs", `<b>✓ ${esc(L.s4.badge)}</b><span>${esc(L.s4.backup)}</span>`);
  const alert = h("div", "alert abs");
  alert.innerHTML = `<div class="ai">${artSVG("camellia")}</div><b>${esc(L.mac.extTitle("HEIC", "jpg"))}</b><p>${esc(L.mac.extBody)}</p>
    <div class="ab"><span class="def">${esc(L.mac.keep("HEIC"))}</span><span class="use">${esc(L.mac.use("jpg"))}</span></div>`;
  alert.querySelector(".ai svg").style.cssText = "width:80px;height:80px;border-radius:14px";
  box(alert, 600, 395);
  world.append(spinner, badge, alert);
  const useBtn = alert.querySelector(".use");
  // icon centre ≈ (716, 299); label ≈ y 380
  const cur = new Cursor(world, [[0, 1150, 820], [0.3, 1150, 820], [0.75, 720, 300], [1.0, 720, 300], [1.4, 752, 383], [2.5, 752, 380], [2.95, 860, 690], [3.3, 860, 690], [4.2, 1100, 700], [6, 1100, 700]],
    [0.85, 1.52, 1.62, 3.05]);
  const burst = new Burst(world, 716, 300, 3.85, 16, 9);
  const k1 = keys(hud, ["return"]), k2 = keys(hud, ["return"]);
  const cap = caption(hud, L.s4.cap);
  return {
    el, dur: 6.0,
    layout() { /* badge sits under the icon */ box(badge, 640, 410); box(spinner, 699, 282); },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.3, [960, 540, 1]], [0.9, [860, 420, 1.72]], [5.3, [860, 420, 1.72]], [6.0, [920, 470, 1.35]]]);
      cur.frame(t);
      me.c.classList.toggle("sel", t >= 0.85);
      const editing = t >= 1.15 && t < 2.35;
      const base = L.s4.base;
      if (editing) {
        let html;
        if (t < 1.6) html = `<span class="hl">${esc(base)}</span>.HEIC`;
        else if (t < 1.8) html = `${esc(base)}.<span class="hl">HEIC</span>`;
        else html = `${esc(base)}.${typed(t, 1.8, 2.15, "jpg")}<span class="caret"></span>`;
        me.lab.className = "desk-label edit"; me.lab.innerHTML = html;
      } else {
        me.lab.className = "desk-label"; me.lab.textContent = base + (t >= 2.35 ? ".jpg" : ".HEIC");
      }
      const a = prog(t, 2.38, 2.6, E.out) * (1 - prog(t, 3.1, 3.25, E.in));
      vis(alert, a); alert.style.transform = `scale(${0.94 + 0.06 * a})`;
      useBtn.classList.toggle("press", t >= 3.02 && t < 3.17);
      vis(spinner, t >= 3.3 && t < 3.8 ? 1 : 0); spinner.firstChild.style.transform = `rotate(${t * 400}deg)`;
      const b = prog(t, 3.85, 4.15, E.back);
      vis(badge, prog(t, 3.85, 4.0, E.lin)); badge.style.transform = `scale(${0.7 + 0.3 * b})`; badge.style.transformOrigin = "0 50%";
      burst.frame(t);
      k1.frame(t, 1.0, 1.55); k2.frame(t, 2.2, 2.75);
      cap.frame(t, 4.0, 5.9);
    },
  };
}

// ================================================================ 5. search in plain words
function sceneSearch() {
  const { el, world, hud } = stageScene();
  desktop(world);
  deskIcons(world, true);
  const menu = h("div", "n-menu abs");
  menu.innerHTML = `<div class="g">監視中 · d1-2B · 待機</div><div class="hr"></div><div class="m-search">検索…<kbd>⌘F</kbd></div><div>ファイルの名前を付け直す…</div>
    <div>フォルダをまとめて整理…</div><div class="hr"></div><div>変更の履歴…</div><div>直前の変更を元に戻す</div><div>一時停止</div><div class="hr"></div>
    <div>ホーム・使い方…</div><div>設定…<kbd>⌘,</kbd></div><div>Nameliaを終了<kbd>⌘Q</kbd></div>`;
  const mSearch = menu.querySelector(".m-search");
  const sw = macWin(world, { x: 330, y: 140, w: 1260, h: 800, title: "Namelia 検索", cls: "full" });
  sw.body.innerHTML = `<div class="s-field" style="top:66px">${MAG}<span class="q"></span></div>
    <div class="s-scope" style="top:124px">検索対象:<span class="chip on">登録済みすべて</span><span class="chip">▱ Desktop</span><span class="chip">▱ Downloads</span><span class="btn sm" style="margin-left:auto">変更…</span></div>
    <div class="s-filter" style="top:168px"><span class="popup">すべての種類</span><span style="flex:1"></span><span class="cnt" style="color:#6e6e73"></span><span class="popup">関連度順</span></div>
    <div class="s-body" style="top:212px"><div class="s-stage"><span class="spin"></span><span class="stg">意味検索で照合中…</span><span>· ファイルを開くと検索を止めます</span><span class="btn sm" style="margin-left:auto">停止</span></div>
    <div class="s-list"></div><div class="s-insp"></div></div>`;
  const q = sw.body.querySelector(".q"), stage = sw.body.querySelector(".s-stage"), spinEl = stage.querySelector(".spin");
  const listEl = sw.body.querySelector(".s-list"), insp = sw.body.querySelector(".s-insp"), cnt = sw.body.querySelector(".cnt");
  const hits = L.s5.hits.map(([n, p, sc, kind]) => {
    const r = h("div", "s-hit");
    const tx = h("div", "", `<div class="ellip" style="max-width:640px">${esc(n)}</div><div class="p">${p}</div>`);
    r.append(thumb(kind, 50), tx, h("span", "sc", sc + "%"));
    listEl.append(r);
    return r;
  });
  const [n0, p0, s0, k0, kl0, d0] = L.s5.hits[0];
  insp.append(Object.assign(thumb(k0, 170), { style: "justify-self:center;width:170px;height:170px" }));
  insp.insertAdjacentHTML("beforeend", `<div><div class="nmx">${esc(n0)}</div><div class="dir">${p0}</div></div>
    <div style="display:flex;gap:8px;align-items:center"><span class="kindchip">${kl0}</span><span class="dir">${d0}</span><b style="margin-left:auto;font-size:13px;color:#6e6e73">${s0}%</b></div>
    <div class="pbar"><b style="width:${s0}%"></b></div><span class="btn">↗ 開く</span><span class="btn">▱ Finderで表示</span>
    <div style="display:flex;gap:8px"><span class="btn" style="flex:1;justify-content:center">名前を付け直す</span><span class="btn" style="flex:1;justify-content:center">元に戻す</span></div>`);
  world.append(menu);
  const dimmer = h("div", "dimmer abs"); hud.prepend(dimmer);
  let icon = [1640, 19];
  const k = keys(hud, ["return"]);
  const cap = caption(hud, L.s5.cap, "big");
  let cur;
  const TYPE = [1.75, 2.45], ENTER = 2.55, HITS = [2.85, 3.0, 3.15], DONE = 3.35;
  return {
    el, dur: 7.2,
    layout() {
      const r = world.querySelector(".mb-namelia").getBoundingClientRect();
      icon = [r.left + r.width / 2, r.top + r.height / 2];
      box(menu, icon[0] - 300, 44);
      const m = mSearch.getBoundingClientRect();
      const target = [m.left + 60, m.top + m.height / 2];
      cur = new Cursor(world, [[0, 1150, 720], [0.25, 1150, 720], [0.7, ...icon], [0.85, ...icon], [1.15, ...target], [1.35, ...target], [1.9, 1050, 760], [7.2, 1050, 760]], [0.78, 1.32]);
    },
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.2, [960, 540, 1]], [0.75, [1500, 240, 1.7]], [1.3, [1500, 240, 1.7]], [1.85, [960, 560, 1.08]],
        [3.3, [960, 560, 1.08]], [3.9, [960, 520, 1.34]], [7.2, [960, 520, 1.34]]]);
      cur.frame(t);
      world.querySelector(".mb-namelia").classList.toggle("on", t >= 0.78 && t < 1.36);
      const m = prog(t, 0.8, 0.95, E.out) * (t < 1.36 ? 1 : 0);
      vis(menu, m); menu.style.transform = `scale(${0.96 + 0.04 * m})`;
      mSearch.classList.toggle("hov", t >= 1.12);
      const w = prog(t, 1.4, 1.65, E.out);
      vis(sw.el, w); sw.el.style.transform = `scale(${0.97 + 0.03 * w})`;
      const txt = typed(t, TYPE[0], TYPE[1], L.s5.query);
      const caret = Math.floor(t * 2.2) % 2 === 0 || (t > TYPE[0] && t < TYPE[1] + 0.1);
      q.innerHTML = txt ? `${esc(txt)}${caret ? '<span class="caret"></span>' : ""}` : `<span class="ph">例：Amazonの請求書、海の写真、先週の会議メモ</span>`;
      const busy = t >= ENTER && t < DONE;
      stage.style.height = (busy ? 46 : 0) + "px";
      spinEl.style.transform = `rotate(${t * 380}deg)`;
      listEl.style.top = (busy ? 46 : 0) + "px";
      insp.style.top = (busy ? 46 : 0) + "px";
      hits.forEach((r, i) => {
        const kk = prog(t, HITS[i], HITS[i] + 0.25, E.out);
        vis(r, kk); r.style.transform = `translateY(${(1 - kk) * 14}px)`;
        r.classList.toggle("sel", i === 0 && t >= DONE + 0.05);
      });
      cnt.textContent = t >= HITS[0] ? `${hits.filter((_, i) => t >= HITS[i]).length}件` : "";
      vis(insp, prog(t, DONE + 0.05, DONE + 0.3, E.out));
      k.frame(t, ENTER - 0.05, ENTER + 0.5);
      // climax: dim the desktop and say it big
      const d = prog(t, 4.2, 4.6, E.io) * (1 - prog(t, 6.0, 6.4, E.io));
      vis(dimmer, d);
      world.style.filter = d > 0.01 ? `blur(${d * 5}px)` : "none";
      cap.frame(t, 4.35, 6.2);
    },
  };
}

// ================================================================ 6. undo from history
function sceneHistory() {
  const { el, world, hud } = stageScene();
  desktop(world);
  deskIcons(world, true);
  const hw = macWin(world, { x: 300, y: 110, w: 1320, h: 820, title: "変更の履歴" });
  hw.body.innerHTML = `<div class="h-head"><b>変更の履歴</b><p>Nameliaが変えた名前や形式は、すべてここから元に戻せます。ファイルを上書きすることはありません。</p></div>
    <div class="h-filter"><span class="h-search">⌕ 履歴を絞り込み…</span><span><span class="cb no" style="display:inline-grid;width:18px;height:18px;vertical-align:-3px;margin-right:6px"></span>復元可能のみ</span></div><div class="h-list"></div>`;
  const listEl = hw.body.querySelector(".h-list");
  const rows = L.s6.rows.map(([kind, a, b, sub]) => {
    const r = h("div", "h-row");
    r.innerHTML = `<span class="ic">${kind === "convert" ? "⟳" : "✎"}</span><div class="h-names"><div class="h-line"><span class="fr strike">${esc(a)}</span><span style="color:#8e8e93">→</span><span class="to">${esc(b)}</span></div>
      <div class="h-sub"><span class="cap">${kind === "convert" ? "形式変換" : "名前変更"}</span><span>${esc(sub)}</span></div></div><span class="right" style="display:flex;align-items:center;gap:14px">${FOLD_BTN}<span class="btn">元に戻す</span></span>`;
    listEl.append(r);
    return r;
  });
  const TARGET = 3, CLICK = 1.15;
  const target = rows[TARGET], right = target.querySelector(".right");
  const cur = new Cursor(world, [[0, 1000, 900], [0.3, 1000, 900], [1.0, 1540, 597], [1.3, 1540, 597], [2.2, 1380, 760], [4.6, 1380, 760]], [CLICK]);
  const cap = caption(hud, L.s6.cap);
  return {
    el, dur: 4.6,
    frame(t) {
      camera(world, t, [[0, [960, 540, 1]], [0.35, [960, 540, 1]], [1.0, [990, 560, 1.42]], [3.9, [990, 560, 1.42]], [4.6, [960, 540, 1.15]]]);
      cur.frame(t);
      const undone = t >= 1.6;
      target.classList.toggle("undone", undone);
      target.querySelector(".fr").className = "fr" + (undone ? "" : " strike");
      target.querySelector(".to").className = "to" + (undone ? " strike" : "");
      if (undone) right.innerHTML = `<span class="done">元に戻しました</span>`;
      else if (t >= CLICK + 0.05) right.innerHTML = `${FOLD_BTN}<span class="spin" style="transform:rotate(${t * 400}deg);margin:0 34px"></span>`;
      else right.innerHTML = `${FOLD_BTN}<span class="btn${t >= CLICK - 0.03 ? " press" : ""}">元に戻す</span>`;
      cap.frame(t, 1.75, 4.5);
    },
  };
}

// ================================================================ 7. summary
function sceneSummary() {
  const { el, world } = stageScene("sum");
  const drift = new Drift(world, 14, 5);
  const title = h("div", "sum-title", accent(L.s7.title));
  const cardsEl = h("div", "sum-cards");
  const cards = L.s7.cards.map(([k, a, b, kind]) => {
    const c = h("div", "sum-card");
    c.append(thumb(kind, 150, { square: kind !== "pdf" }));
    c.insertAdjacentHTML("beforeend", `<div class="k">${esc(k)}</div><div class="o">${esc(a)}</div><div style="color:#c8102e;font-size:22px">↓</div><div class="n">${esc(b)}</div>`);
    cardsEl.append(c);
    return c;
  });
  const chips = h("div", "sum-chips", L.s7.chips.map((c) => `<span>${esc(c)}</span>`).join(""));
  world.append(title, cardsEl, chips);
  return {
    el, dur: 3.6,
    frame(t) {
      drift.frame(t + 5);
      const k = prog(t, 0, 0.45, E.out);
      vis(title, k); title.style.transform = `translateY(${(1 - k) * 20}px)`;
      cards.forEach((c, i) => {
        const kk = prog(t, 0.2 + i * 0.12, 0.6 + i * 0.12, E.out);
        vis(c, kk); c.style.transform = `translateY(${(1 - kk) * 40}px)`;
        const n = c.querySelector(".n");
        n.style.opacity = prog(t, 0.75 + i * 0.15, 1.05 + i * 0.15, E.out);
      });
      [...chips.children].forEach((s, i) => {
        const kk = prog(t, 1.5 + i * 0.12, 1.85 + i * 0.12, E.back);
        vis(s, prog(t, 1.5 + i * 0.12, 1.65 + i * 0.12, E.lin)); s.style.transform = `scale(${0.8 + 0.2 * kk})`;
      });
    },
  };
}

// ================================================================ 8. end card
function sceneEnd() {
  const { el, world } = stageScene("dark");
  world.append(h("div", "glow"));
  const drift = new Drift(world, 30, 23);
  const icon = h("img", "end-icon"); icon.src = APP_ICON; icon.style.top = "236px";
  const name = h("div", "end-name", "Namelia");
  const tag = h("div", "end-tag", esc(L.end.tagline));
  const sub = h("div", "end-sub", esc(L.end.sub));
  const url = h("div", "end-url", "namelia.arils.jp");
  world.append(icon, name, tag, sub, url);
  const rise = (e, t, a) => { const k = prog(t, a, a + 0.5, E.out); vis(e, k); e.style.transform = `translateY(${(1 - k) * 22}px)`; };
  return {
    el, dur: 3.8,
    frame(t) {
      drift.frame(t + 8);
      const k = prog(t, 0, 0.55, E.out);
      vis(icon, k); icon.style.transform = `scale(${0.85 + 0.15 * k})`;
      rise(name, t, 0.15); rise(tag, t, 0.4); rise(sub, t, 0.6); rise(url, t, 0.7);
    },
  };
}

const SCENES = [sceneHook, sceneScreenshot, sceneDownloads, sceneTidy, sceneConvert, sceneSearch, sceneHistory, sceneSummary, sceneEnd];
