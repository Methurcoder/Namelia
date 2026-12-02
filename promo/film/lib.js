// Building blocks for the promo film: timing helpers, illustrations, a light macOS desktop, cursor,
// captions and petal bursts. Everything on screen is a pure function of time, so render.mjs can seek to any
// frame and capture it.
const W = 1920, H = 1080;
const LANG = new URLSearchParams(location.search).get("lang") === "en" ? "en" : "ja";
const L = STR[LANG];

// ---------------------------------------------------------------- timing
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const lerp = (a, b, k) => a + (b - a) * k;
const E = {
  lin: (x) => x,
  out: (x) => 1 - Math.pow(1 - x, 3),
  in: (x) => x * x * x,
  io: (x) => (x < 0.5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2),
  back: (x) => 1 + 2.4 * Math.pow(x - 1, 3) + 1.4 * Math.pow(x - 1, 2),
};
/** 0→1 between times a and b. */
const prog = (t, a, b, e = E.io) => e(clamp((t - a) / (b - a)));
/** Interpolate keyframes [[time, value], …]; values are numbers or arrays of numbers. */
function kf(t, keys, e = E.io) {
  if (t <= keys[0][0]) return keys[0][1];
  for (let i = 1; i < keys.length; i++) {
    const [t1, v1] = keys[i];
    if (t <= t1) {
      const [t0, v0] = keys[i - 1];
      const k = e(clamp((t - t0) / (t1 - t0)));
      return Array.isArray(v0) ? v0.map((v, j) => lerp(v, v1[j], k)) : lerp(v0, v1, k);
    }
  }
  return keys[keys.length - 1][1];
}
function rng(seed) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

// ---------------------------------------------------------------- DOM
function h(tag, cls, html) {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (html != null) el.innerHTML = html;
  return el;
}
function box(el, x, y, w, hh) {
  Object.assign(el.style, { left: x + "px", top: y + "px" });
  if (w != null) el.style.width = w + "px";
  if (hh != null) el.style.height = hh + "px";
  return el;
}
function vis(el, o) {
  el.style.opacity = o;
  // "" (not "visible") so a hidden scene hides everything inside it
  el.style.visibility = o <= 0.002 ? "hidden" : "";
}
const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");
const accent = (s) => esc(s).replace(/\{(.+?)\}/g, "<em>$1</em>");
/** World camera: keys are [time, [focusX, focusY, scale]]. */
function camera(world, t, keys) {
  let [x, y, s] = kf(t, keys);
  // never show past the edge of the desktop
  x = clamp(x, W / (2 * s), W - W / (2 * s));
  y = clamp(y, H / (2 * s), H - H / (2 * s));
  world.style.transform = `translate(${W / 2 - x * s}px, ${H / 2 - y * s}px) scale(${s})`;
}

// ---------------------------------------------------------------- illustrations (flat, made up)
const ART = {
  booking: `<rect width="160" height="120" fill="#f3f5f8"/><rect width="160" height="18" fill="#17325c"/>
    <rect x="8" y="6" width="34" height="6" rx="2" fill="#fff" opacity=".9"/>
    <rect x="28" y="28" width="104" height="80" rx="6" fill="#fff"/><circle cx="80" cy="46" r="9" fill="#2fae6a"/>
    <path d="M75.5 46l3 3 6-6" stroke="#fff" stroke-width="2.4" fill="none" stroke-linecap="round"/>
    <rect x="50" y="61" width="60" height="5" rx="2" fill="#24262e"/><rect x="58" y="72" width="44" height="7" rx="2" fill="#17325c"/>
    <rect x="46" y="86" width="68" height="3.5" rx="1.5" fill="#b9bfca"/><rect x="54" y="94" width="52" height="3.5" rx="1.5" fill="#b9bfca"/>`,
  latte: `<rect width="160" height="120" fill="#8a5a3b"/><rect y="70" width="160" height="50" fill="#6e4329"/>
    <ellipse cx="80" cy="62" rx="44" ry="38" fill="#f4efe6"/><ellipse cx="80" cy="60" rx="34" ry="29" fill="#b77a45"/>
    <path d="M80 76c-14-9-18-16-12-21 4-3 9-1 12 3 3-4 8-6 12-3 6 5 2 12-12 21z" fill="#f6ead7"/>
    <path d="M122 54c12 0 12 16 0 16" stroke="#f4efe6" stroke-width="6" fill="none"/>`,
  chat: `<rect width="160" height="120" fill="#eef1f5"/><rect width="160" height="16" fill="#fff"/>
    <rect x="10" y="24" width="78" height="16" rx="8" fill="#fff"/><rect x="62" y="46" width="88" height="16" rx="8" fill="#2fae6a"/>
    <rect x="10" y="68" width="96" height="16" rx="8" fill="#fff"/><rect x="84" y="90" width="66" height="16" rx="8" fill="#2fae6a"/>`,
  beach: `<defs><linearGradient id="bsky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#f7a072"/><stop offset="1" stop-color="#fbd3a1"/></linearGradient></defs>
    <rect width="160" height="120" fill="url(#bsky)"/><circle cx="104" cy="60" r="16" fill="#fff3c4"/>
    <rect y="66" width="160" height="30" fill="#3f8fb5"/><path d="M0 72h160M0 80h160" stroke="#9fd0e6" stroke-width="2" opacity=".6"/>
    <path d="M0 96q80-14 160 0v24H0z" fill="#f2d7a6"/>`,
  demo: `<rect width="160" height="120" fill="#2b2d33"/><rect x="16" y="16" width="128" height="88" rx="6" fill="#f4f4f6"/>
    <rect x="16" y="16" width="128" height="12" rx="6" fill="#e1e2e6"/><circle cx="24" cy="22" r="2.4" fill="#ff5f57"/><circle cx="31" cy="22" r="2.4" fill="#febc2e"/><circle cx="38" cy="22" r="2.4" fill="#28c840"/>
    <rect x="70" y="40" width="54" height="52" rx="4" fill="#fff" stroke="#d3d4d9"/><rect x="74" y="46" width="40" height="5" rx="2" fill="#9aa0ad"/>
    <rect x="74" y="56" width="46" height="7" rx="2" fill="#c8102e"/><rect x="74" y="68" width="34" height="5" rx="2" fill="#9aa0ad"/><rect x="74" y="78" width="42" height="5" rx="2" fill="#9aa0ad"/>
    <path d="M66 52l9 20 3-8 8-3z" fill="#111" stroke="#fff" stroke-width="1.4"/>`,
  curry: `<rect width="160" height="120" fill="#c9b79c"/><ellipse cx="80" cy="62" rx="62" ry="44" fill="#fbfaf7"/>
    <ellipse cx="80" cy="62" rx="50" ry="34" fill="#f1ede4"/><path d="M34 62c6-26 50-34 64-12 6 10-6 30-26 32-22 2-40-4-38-20z" fill="#fffefa"/>
    <path d="M70 46c20-14 52-6 58 12 4 16-18 26-40 22-14-3-30-20-18-34z" fill="#b8741c"/>
    <circle cx="96" cy="56" r="6" fill="#e0a23a"/><circle cx="110" cy="66" r="5" fill="#d06a2a"/><circle cx="88" cy="70" r="5" fill="#e8c06a"/>`,
  board: `<rect width="160" height="120" fill="#e9ecef"/><rect x="10" y="10" width="140" height="100" rx="4" fill="#fff" stroke="#c9ced6" stroke-width="2"/>
    <path d="M22 30h56M22 42h40M22 54h50" stroke="#2b5fb8" stroke-width="3" stroke-linecap="round"/>
    <rect x="96" y="24" width="22" height="22" fill="#ffd54f"/><rect x="122" y="30" width="20" height="20" fill="#ff8a80"/><rect x="100" y="54" width="22" height="22" fill="#a5d6a7"/>
    <path d="M22 80c14-10 28 8 44-2s26 6 40-4" stroke="#c8102e" stroke-width="3" fill="none" stroke-linecap="round"/>`,
  camellia: `<rect width="160" height="120" fill="#1f3b24"/><ellipse cx="30" cy="30" rx="30" ry="14" fill="#2f5d3a" transform="rotate(-30 30 30)"/>
    <ellipse cx="132" cy="94" rx="32" ry="14" fill="#2f5d3a" transform="rotate(-20 132 94)"/><ellipse cx="134" cy="26" rx="26" ry="11" fill="#3c6f47" transform="rotate(25 134 26)"/>
    <g transform="translate(80 62)"><circle r="40" fill="#a50d26"/>
    <g fill="#c8102e">${[0, 72, 144, 216, 288].map((a) => `<ellipse rx="20" ry="26" transform="rotate(${a}) translate(0 -20)"/>`).join("")}</g>
    <g fill="#e2324c">${[36, 108, 180, 252, 324].map((a) => `<ellipse rx="13" ry="17" transform="rotate(${a}) translate(0 -12)"/>`).join("")}</g>
    <circle r="10" fill="#f2c94c"/><circle r="5" fill="#e9a825"/></g>`,
  autumn: `<rect width="160" height="120" fill="#bfe0f2"/><circle cx="34" cy="56" r="34" fill="#d9432a"/><circle cx="84" cy="44" r="30" fill="#ee8a2a"/>
    <circle cx="132" cy="58" r="32" fill="#c8102e"/><circle cx="64" cy="70" r="22" fill="#f2b03a"/>
    <rect y="86" width="160" height="34" fill="#5d7f4a"/><path d="M20 100q60-26 120 0" stroke="#7a4b2a" stroke-width="5" fill="none"/>`,
  music: `<defs><linearGradient id="mg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#3b1f5c"/><stop offset="1" stop-color="#c8102e"/></linearGradient></defs>
    <rect width="160" height="120" fill="url(#mg)"/><circle cx="80" cy="60" r="34" fill="none" stroke="#f6d98a" stroke-width="2" opacity=".5"/>
    <path d="M72 78V40l26-6v36" stroke="#f6d98a" stroke-width="5" fill="none"/><circle cx="66" cy="78" r="8" fill="#f6d98a"/><circle cx="92" cy="72" r="8" fill="#f6d98a"/>`,
};
const VIDEO = new Set(["demo"]);
const DOCS = { pdf: ["PDF", "#d93a3a"], docx: ["DOCX", "#2f6bd8"], zip: ["ZIP", "#8a8f99"], txt: ["TXT", "#8a8f99"] };

function artSVG(kind) {
  return `<svg viewBox="0 0 160 120" preserveAspectRatio="xMidYMid slice">${ART[kind]}</svg>`;
}
/** A document icon (white page with a coloured label), viewBox 100×120. */
function docSVG(type) {
  const [label, color] = DOCS[type];
  return `<svg viewBox="0 0 100 120"><path d="M14 4h50l26 26v82a4 4 0 0 1-4 4H14a4 4 0 0 1-4-4V8a4 4 0 0 1 4-4z" fill="#fff" stroke="#c9ccd3" stroke-width="2"/>
    <path d="M64 4v22a4 4 0 0 0 4 4h22" fill="#eef0f3" stroke="#c9ccd3" stroke-width="2"/>
    <path d="M24 46h52M24 56h52M24 66h40" stroke="#dadde3" stroke-width="4" stroke-linecap="round"/>
    <rect x="18" y="80" width="64" height="22" rx="4" fill="${color}"/>
    <text x="50" y="96" text-anchor="middle" font-family="-apple-system, Helvetica" font-weight="700" font-size="14" fill="#fff">${label}</text></svg>`;
}
const FOLDER = `<svg viewBox="0 0 100 80"><path d="M6 14a6 6 0 0 1 6-6h24l8 8h44a6 6 0 0 1 6 6v6H6z" fill="#4a9be6"/>
  <path d="M6 24h88v46a6 6 0 0 1-6 6H12a6 6 0 0 1-6-6z" fill="url(#fg)"/>
  <defs><linearGradient id="fg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#8ccbfa"/><stop offset="1" stop-color="#5eaef0"/></linearGradient></defs></svg>`;

/** A file thumbnail as Finder draws it: photos with a white border, videos as a frame, documents as icons. */
function thumb(kind, size, opts = {}) {
  const el = h("div", "thumb");
  el.style.width = el.style.height = size + "px";
  if (kind === "folder") el.innerHTML = FOLDER;
  else if (DOCS[kind]) el.innerHTML = docSVG(kind);
  else {
    const ratio = opts.square ? 1 : 0.75;
    const inner = h("div", "photo" + (VIDEO.has(kind) ? " video" : ""), artSVG(kind));
    inner.style.width = size * (opts.square ? 0.86 : 0.92) + "px";
    inner.style.height = size * (opts.square ? 0.86 : 0.92) * ratio + "px";
    el.append(inner);
  }
  return el;
}

// ---------------------------------------------------------------- macOS pieces
const MENUBAR_ICON = "../../app/Namelia/Assets.xcassets/MenuBarIcon.imageset/MenuBarIcon@2x.png";
const APP_ICON = "../../assets/namelia-icon.svg";

function desktop(world) {
  world.append(h("div", "wallpaper"));
  const bar = h("div", "menubar");
  bar.innerHTML = `<span class="mb-app">${L.mac.app}</span>${L.mac.menus.map((m) => `<span>${m}</span>`).join("")}
    <span class="mb-right"><img class="mb-namelia" src="${MENUBAR_ICON}">
    <svg class="mb-ico" viewBox="0 0 24 24"><path d="M12 18.5l2.3-2.6a3.2 3.2 0 0 0-4.6 0zM6.6 12.8l1.7 1.8a5.3 5.3 0 0 1 7.4 0l1.7-1.8a7.8 7.8 0 0 0-10.8 0zM3 9.2l1.7 1.8a10.4 10.4 0 0 1 14.6 0L21 9.2a12.9 12.9 0 0 0-18 0z" fill="#111"/></svg>
    <svg class="mb-ico" viewBox="0 0 30 16"><rect x="1" y="2" width="24" height="12" rx="3.5" fill="none" stroke="#111" stroke-width="1.4" opacity=".55"/><rect x="3" y="4" width="17" height="8" rx="2" fill="#111"/><rect x="26.5" y="6" width="2" height="4" rx="1" fill="#111" opacity=".55"/></svg>
    <span class="mb-clock">${L.mac.clock}</span></span>`;
  world.append(bar);
  return bar;
}

function deskIcon(parent, kind, label, x, y, size = 92) {
  const el = h("div", "desk-icon");
  box(el, x - 90, y, 180);
  const t = thumb(kind, size);
  const lab = h("div", "desk-label", esc(label));
  el.append(t, lab);
  parent.append(el);
  return { el, thumb: t, label: lab };
}

function macWin(parent, { x, y, w, h: hh, title = "", cls = "" }) {
  const el = h("div", "mac-win " + cls);
  box(el, x, y, w, hh);
  el.innerHTML = `<div class="titlebar"><i></i><i></i><i></i><span class="wt">${esc(title)}</span></div><div class="win-body"></div>`;
  parent.append(el);
  return { el, body: el.querySelector(".win-body"), title: el.querySelector(".wt") };
}

function finderWin(parent, { x, y, w, h: hh, title, sel }) {
  const el = h("div", "mac-win finder");
  box(el, x, y, w, hh);
  el.innerHTML = `<div class="f-side"><div class="lights"><i></i><i></i><i></i></div><div class="f-head">${L.mac.sideHead}</div>
    ${L.mac.sidebar.map((s, i) => `<div class="f-item${i === sel ? " on" : ""}"><span class="f-glyph"></span>${s}</div>`).join("")}</div>
    <div class="f-main"><div class="f-toolbar"><span class="chev">‹</span><span class="chev dim">›</span><b>${esc(title)}</b></div><div class="f-content"></div></div>`;
  parent.append(el);
  return { el, content: el.querySelector(".f-content") };
}

/** A name that changes from `a` to `b`: both are stacked and crossfaded with a short blur. */
function swapName(a, b, cls = "") {
  const el = h("span", "swap " + cls, `<span class="sa">${esc(a)}</span><span class="sb">${esc(b)}</span>`);
  el.frame = (t, t0, d = 0.45) => {
    const k = prog(t, t0, t0 + d, E.io);
    const A = el.firstChild, B = el.lastChild;
    A.style.opacity = 1 - k; A.style.filter = `blur(${k * 6}px)`;
    B.style.opacity = k; B.style.filter = `blur(${(1 - k) * 6}px)`;
    // a warm glow behind the new name that fades away again
    const g = prog(t, t0, t0 + 0.25, E.out) * (1 - prog(t, t0 + 0.9, t0 + 1.8, E.io));
    el.style.setProperty("--glow", g.toFixed(3));
  };
  return el;
}

// ---------------------------------------------------------------- cursor
const ARROW = `<svg viewBox="0 0 28 40" width="28" height="40"><path d="M3 2v30l7.5-7 5 11.5 5-2.2-5-11.3H25z" fill="#111" stroke="#fff" stroke-width="2.2" stroke-linejoin="round"/></svg>`;
const CROSS = `<svg viewBox="0 0 40 40" width="40" height="40"><path d="M20 2v36M2 20h36" stroke="#fff" stroke-width="4"/><path d="M20 2v36M2 20h36" stroke="#111" stroke-width="1.6"/></svg>`;
class Cursor {
  /** path: [[t, x, y], …]; clicks: [t, …]; cross: [[from, to], …] spans drawn as a crosshair. */
  constructor(parent, path, clicks = [], cross = []) {
    this.path = path.map(([t, x, y]) => [t, [x, y]]);
    this.clicks = clicks; this.cross = cross;
    this.ring = h("div", "click-ring");
    this.el = h("div", "cursor", ARROW);
    this.cx = h("div", "cursor cross", CROSS);
    parent.append(this.ring, this.el, this.cx);
  }
  frame(t) {
    const [x, y] = kf(t, this.path);
    const crossOn = this.cross.some(([a, b]) => t >= a && t < b);
    const press = this.clicks.some((c) => t >= c - 0.03 && t < c + 0.12);
    const s = press ? 0.86 : 1;
    this.el.style.transform = `translate(${x - 3}px, ${y - 2}px) scale(${s})`;
    this.cx.style.transform = `translate(${x - 20}px, ${y - 20}px)`;
    vis(this.el, crossOn ? 0 : 1);
    vis(this.cx, crossOn ? 1 : 0);
    const last = this.clicks.filter((c) => t >= c).pop();
    const u = last == null ? 1 : (t - last) / 0.45;
    if (u >= 0 && u < 1) {
      vis(this.ring, 0.55 * (1 - u));
      this.ring.style.transform = `translate(${x}px, ${y}px) scale(${0.3 + E.out(u) * 0.9})`;
    } else vis(this.ring, 0);
    return [x, y];
  }
}

// ---------------------------------------------------------------- captions, keys, petals
function caption(hud, [title, sub], cls = "") {
  const el = h("div", "caption " + cls, `<div class="cap-title">${accent(title)}</div><div class="cap-sub">${esc(sub)}</div>`);
  hud.append(el);
  el.frame = (t, tin, tout) => {
    const k = prog(t, tin, tin + 0.55, E.out) * (1 - prog(t, tout - 0.35, tout, E.in));
    vis(el, k);
    el.style.transform = `translateY(${(1 - k) * 22}px)`;
    el.style.filter = `blur(${(1 - k) * 10}px)`;
  };
  return el;
}
function keys(hud, list) {
  const el = h("div", "keys", list.map((k) => `<kbd>${k}</kbd>`).join(""));
  hud.append(el);
  el.frame = (t, tin, tout) => {
    const k = prog(t, tin, tin + 0.25, E.out) * (1 - prog(t, tout - 0.25, tout, E.in));
    vis(el, k);
    el.style.transform = `translateY(${(1 - k) * 12}px)`;
  };
  return el;
}
const PETAL = (c) => `<svg viewBox="-10 -12 20 24"><path d="M0-11C8-9 7 6 0 11-7 6-8-9 0-11z" fill="${c}"/></svg>`;
const PETAL_COLORS = ["#c8102e", "#e8475f", "#f58a9b", "#e9b949", "#a50d26"];
/** Petals that burst out of (x, y) at t0 and drift down. */
class Burst {
  constructor(parent, x, y, t0, n = 14, seed = 7, spread = 1) {
    const r = rng(seed);
    this.t0 = t0; this.x = x; this.y = y;
    this.p = Array.from({ length: n }, () => {
      const el = h("div", "petal", PETAL(PETAL_COLORS[Math.floor(r() * PETAL_COLORS.length)]));
      parent.append(el);
      const a = -Math.PI / 2 + (r() - 0.5) * Math.PI * 1.7;
      return { el, a, d: (50 + r() * 90) * spread, rot: r() * 360, spin: (r() - 0.5) * 400, s: 0.7 + r() * 0.7, life: 1.1 + r() * 0.6 };
    });
  }
  frame(t) {
    for (const q of this.p) {
      const u = (t - this.t0) / q.life;
      if (u < 0 || u > 1) { vis(q.el, 0); continue; }
      const d = E.out(u) * q.d;
      const x = this.x + Math.cos(q.a) * d, y = this.y + Math.sin(q.a) * d + u * u * 60;
      vis(q.el, Math.sin(Math.PI * Math.min(u * 1.6, 1)) * (1 - u * 0.4));
      q.el.style.transform = `translate(${x}px, ${y}px) rotate(${q.rot + q.spin * u}deg) scale(${q.s})`;
    }
  }
}
/** Slow falling petals for the dark title cards. */
class Drift {
  constructor(parent, n, seed) {
    const r = rng(seed);
    this.p = Array.from({ length: n }, () => {
      const el = h("div", "petal drift", PETAL(PETAL_COLORS[Math.floor(r() * 3)]));
      parent.append(el);
      return { el, x: r() * W, y: r() * H, v: 40 + r() * 50, sway: 20 + r() * 40, ph: r() * 6, rot: r() * 360, spin: (r() - 0.5) * 60, s: 0.8 + r() * 1.2, o: 0.25 + r() * 0.45 };
    });
  }
  frame(t) {
    for (const q of this.p) {
      const y = ((q.y + q.v * t) % (H + 60)) - 30;
      const x = q.x + Math.sin(t * 0.8 + q.ph) * q.sway;
      vis(q.el, q.o);
      q.el.style.transform = `translate(${x}px, ${y}px) rotate(${q.rot + q.spin * t}deg) scale(${q.s})`;
    }
  }
}
/** A typed string at time t (chars appear evenly between t0 and t1). */
const typed = (t, t0, t1, s) => s.slice(0, Math.round(clamp((t - t0) / (t1 - t0)) * s.length));
