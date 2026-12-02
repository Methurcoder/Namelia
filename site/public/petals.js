// Camellia petals that scatter and regather into each kind of file as the page scrolls:
// camellia → photo → video → document → audio → convert → lens. Each shape is painted on a small
// offscreen canvas; every petal takes a point (and the colour) from it.
(() => {
  "use strict";
  const canvas = document.getElementById("petals");
  const ctx = canvas.getContext("2d");
  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const small = () => innerWidth < 1000;
  const N = small() ? 700 : 1500;
  const S = 260; // offscreen shape size

  const C = {
    crimson: "#c8102e", deep: "#7d0a1e", rose: "#e8475f", blush: "#f58a9b",
    gold: "#e9b949", amber: "#c98a1b", ivory: "#f7ead8", leaf: "#2f5d3a",
  };

  // ---------------------------------------------------------------- shapes
  function paint(draw) {
    const c = document.createElement("canvas");
    c.width = c.height = S;
    const g = c.getContext("2d");
    draw(g);
    const data = g.getImageData(0, 0, S, S).data;
    const pts = [];
    const at = (x, y) => (x < 0 || y < 0 || x >= S || y >= S) ? -1 : (y * S + x) * 4;
    const same = (i, j) => j >= 0 && data[j + 3] > 160 &&
      Math.abs(data[i] - data[j]) + Math.abs(data[i + 1] - data[j + 1]) + Math.abs(data[i + 2] - data[j + 2]) < 40;
    for (let y = 0; y < S; y += 2) for (let x = 0; x < S; x += 2) {
      const i = at(x, y);
      if (data[i + 3] <= 160) continue;
      const pt = [x / S - 0.5, y / S - 0.5, `rgb(${data[i]},${data[i + 1]},${data[i + 2]})`];
      // Edges (outline or colour change) get extra petals so the shape reads clearly.
      const edge = !same(i, at(x - 3, y)) || !same(i, at(x + 3, y)) || !same(i, at(x, y - 3)) || !same(i, at(x, y + 3));
      pts.push(pt);
      if (edge) pts.push(pt, pt, pt);
    }
    // Evenly pick N points (shuffled so neighbours do not stay neighbours between shapes).
    const out = [];
    for (let k = 0; k < N; k++) out.push(pts[Math.floor(((k * 2654435761) >>> 0) % pts.length)] || [0, 0, C.crimson]);
    for (let k = out.length - 1; k > 0; k--) { const j = (k * 7919 + 13) % (k + 1); [out[k], out[j]] = [out[j], out[k]]; }
    return out;
  }
  const rr = (g, x, y, w, h, r) => { g.beginPath(); g.roundRect(x, y, w, h, r); };

  const SHAPES = {
    camellia: paint((g) => {
      g.translate(S / 2, S / 2);
      const petal = (rot, len, wid, col) => {
        g.save(); g.rotate(rot);
        g.beginPath(); g.moveTo(0, 0);
        g.bezierCurveTo(wid, -len * 0.25, wid * 1.05, -len * 0.9, 0, -len);
        g.bezierCurveTo(-wid * 1.05, -len * 0.9, -wid, -len * 0.25, 0, 0);
        g.fillStyle = col; g.fill(); g.restore();
      };
      // two leaves
      g.save(); g.rotate(-0.9); g.beginPath(); g.ellipse(0, -112, 22, 34, 0, 0, Math.PI * 2); g.fillStyle = C.leaf; g.fill(); g.restore();
      g.save(); g.rotate(2.3); g.beginPath(); g.ellipse(0, -112, 20, 32, 0, 0, Math.PI * 2); g.fillStyle = C.leaf; g.fill(); g.restore();
      for (let i = 0; i < 6; i++) petal(i * Math.PI / 3, 104, 62, i % 2 ? C.crimson : C.deep);
      for (let i = 0; i < 6; i++) petal(i * Math.PI / 3 + 0.5, 74, 44, i % 2 ? C.rose : C.crimson);
      for (let i = 0; i < 5; i++) petal(i * Math.PI * 0.4 + 0.2, 46, 30, C.blush);
      g.beginPath(); g.arc(0, 0, 24, 0, Math.PI * 2); g.fillStyle = C.gold; g.fill();
      g.beginPath(); g.arc(0, 0, 12, 0, Math.PI * 2); g.fillStyle = C.amber; g.fill();
    }),
    photo: paint((g) => {
      rr(g, 30, 50, 200, 160, 14); g.fillStyle = C.ivory; g.fill();
      rr(g, 44, 64, 172, 132, 6); g.fillStyle = C.blush; g.fill();
      g.beginPath(); g.moveTo(44, 196); g.lineTo(104, 116); g.lineTo(144, 160); g.lineTo(172, 132); g.lineTo(216, 196); g.closePath();
      g.fillStyle = C.crimson; g.fill();
      g.beginPath(); g.arc(178, 96, 16, 0, Math.PI * 2); g.fillStyle = C.gold; g.fill();
    }),
    video: paint((g) => {
      rr(g, 24, 56, 212, 140, 18); g.fillStyle = C.crimson; g.fill();
      for (let i = 0; i < 7; i++) { rr(g, 36 + i * 29, 62, 16, 10, 3); g.fillStyle = C.ivory; g.fill(); rr(g, 36 + i * 29, 180, 16, 10, 3); g.fill(); }
      g.beginPath(); g.moveTo(100, 86); g.lineTo(100, 168); g.lineTo(172, 127); g.closePath(); g.fillStyle = C.gold; g.fill();
    }),
    document: paint((g) => {
      g.beginPath(); g.moveTo(62, 22); g.lineTo(166, 22); g.lineTo(208, 64); g.lineTo(208, 238); g.lineTo(62, 238); g.closePath();
      g.fillStyle = C.ivory; g.fill();
      g.beginPath(); g.moveTo(166, 22); g.lineTo(166, 64); g.lineTo(208, 64); g.closePath(); g.fillStyle = C.gold; g.fill();
      rr(g, 80, 80, 74, 16, 6); g.fillStyle = C.crimson; g.fill();
      for (let i = 0; i < 6; i++) { rr(g, 80, 112 + i * 18, i % 3 === 2 ? 70 : 108, 8, 4); g.fillStyle = C.rose; g.fill(); }
      rr(g, 80, 214, 54, 12, 6); g.fillStyle = C.deep; g.fill();
    }),
    audio: paint((g) => {
      const bars = [30, 58, 96, 140, 110, 170, 128, 84, 150, 104, 66, 40];
      bars.forEach((h, i) => { rr(g, 26 + i * 18, 130 - h / 2, 11, h, 6); g.fillStyle = i % 3 === 1 ? C.gold : (i % 2 ? C.rose : C.crimson); g.fill(); });
    }),
    convert: paint((g) => {
      // two files and a turning arrow: .heic → .jpg
      rr(g, 18, 70, 92, 118, 10); g.fillStyle = C.blush; g.fill();
      rr(g, 30, 150, 68, 22, 6); g.fillStyle = C.deep; g.fill();
      rr(g, 150, 70, 92, 118, 10); g.fillStyle = C.ivory; g.fill();
      rr(g, 162, 150, 68, 22, 6); g.fillStyle = C.crimson; g.fill();
      g.beginPath(); g.moveTo(170, 132); g.lineTo(196, 96); g.lineTo(214, 120); g.lineTo(226, 108); g.lineTo(234, 132); g.closePath(); g.fillStyle = C.rose; g.fill();
      g.lineCap = "round"; g.strokeStyle = C.gold; g.lineWidth = 12;
      g.beginPath(); g.arc(130, 72, 34, Math.PI * 1.08, Math.PI * 1.92); g.stroke();
      g.beginPath(); g.moveTo(150, 46); g.lineTo(162, 66); g.lineTo(140, 70); g.closePath(); g.fillStyle = C.gold; g.fill();
    }),
    lens: paint((g) => {
      rr(g, 30, 44, 150, 118, 12); g.fillStyle = C.ivory; g.fill();
      g.beginPath(); g.moveTo(42, 150); g.lineTo(88, 96); g.lineTo(118, 128); g.lineTo(168, 150); g.closePath(); g.fillStyle = C.blush; g.fill();
      g.lineCap = "round"; g.strokeStyle = C.gold; g.lineWidth = 22;
      g.beginPath(); g.moveTo(196, 192); g.lineTo(232, 228); g.stroke();
      g.beginPath(); g.arc(160, 156, 50, 0, Math.PI * 2); g.fillStyle = C.ivory; g.fill();
      g.lineWidth = 14; g.strokeStyle = C.gold; g.stroke();
      rr(g, 128, 138, 64, 10, 5); g.fillStyle = C.crimson; g.fill();
      rr(g, 128, 158, 50, 8, 4); g.fillStyle = C.rose; g.fill();
    }),
    drift: null, // after the story: petals fall freely
  };

  // ---------------------------------------------------------------- petals
  const petals = Array.from({ length: N }, (_, i) => ({
    x: Math.random() * innerWidth, y: Math.random() * innerHeight,
    rot: Math.random() * Math.PI * 2, spin: (Math.random() - 0.5) * 0.04,
    size: 2.8 + Math.random() * 3.2, seed: Math.random() * 1000,
    sx: (Math.random() - 0.5), sy: (Math.random() - 0.5), // scatter direction
    color: C.crimson, i,
  }));

  let W = 0, H = 0, dpr = 1;
  function resize() {
    dpr = Math.min(devicePixelRatio || 1, 2);
    W = innerWidth; H = innerHeight;
    canvas.width = W * dpr; canvas.height = H * dpr;
    canvas.style.width = W + "px"; canvas.style.height = H + "px";
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  resize();
  addEventListener("resize", resize);

  // Where the shape sits on screen for a given section (right side on wide screens).
  const anchors = () => Array.from(document.querySelectorAll("[data-shape]")).map((el) => {
    const r = el.getBoundingClientRect();
    return { el, shape: el.dataset.shape, mid: r.top + r.height / 2 };
  });
  function frameTarget() {
    const list = anchors();
    // Find the two sections around the viewport centre and how far between them we are.
    const c = H / 2;
    let a = list[0], b = list[0], t = 0;
    for (let k = 0; k < list.length; k++) {
      if (list[k].mid <= c) { a = list[k]; b = list[k + 1] || list[k]; }
    }
    if (a !== b) t = Math.min(Math.max((c - a.mid) / (b.mid - a.mid), 0), 1);
    // Hold each shape around its section's centre; morph only in the middle stretch.
    const raw = t;
    t = Math.min(Math.max((t - MORPH_FROM) / (MORPH_TO - MORPH_FROM), 0), 1);
    const last = list[list.length - 1];
    const past = last.mid < -H * 0.2; // scrolled past the story
    return { a: a.shape, b: b.shape, t, raw, elA: a.el, elB: b.el, first: list[0].el, past };
  }
  const MORPH_FROM = 0.32, MORPH_TO = 0.68;

  // Never leave a shape half-made: when scrolling stops in the middle of a morph, finish the move
  // in the direction the reader was going (one flick down = the next kind of file).
  let lastY = scrollY, dir = 1, touching = false, idle = 0;
  const settleSoon = () => { clearTimeout(idle); idle = setTimeout(settle, 160); };
  function settle() {
    if (touching) return;
    const f = frameTarget();
    if (f.past || f.elA === f.elB || f.raw <= MORPH_FROM || f.raw >= MORPH_TO) return;
    const el = dir > 0 ? f.elB : f.elA;
    const r = el.getBoundingClientRect();
    const top = el === f.first ? 0 : scrollY + r.top + r.height / 2 - H / 2;
    scrollTo({ top, behavior: reduce ? "auto" : "smooth" });
  }
  addEventListener("scroll", () => {
    const y = scrollY;
    if (y !== lastY) dir = y > lastY ? 1 : -1;
    lastY = y;
    clearTimeout(idle); // still moving (momentum included)
    if (!("onscrollend" in window)) settleSoon();
  }, { passive: true });
  addEventListener("scrollend", settle);
  addEventListener("touchstart", () => { touching = true; clearTimeout(idle); }, { passive: true });
  // A finger lifted without a flick ends no scroll, so check once; a flick keeps scrolling and cancels this.
  addEventListener("touchend", () => { touching = false; settleSoon(); }, { passive: true });

  // The shape never sits on the text: beside the text column on wide (landscape) screens, and in the
  // band between the nav and the hero text on tall (portrait) ones. Matches the media queries in style.css.
  const portrait = matchMedia("(max-width: 999px) and (orientation: portrait)");
  const heroText = document.querySelector(".hero-text");
  let textRight = 0, bandTop = 0, bandBottom = 0, measuredFor = "";
  if ("ResizeObserver" in window && heroText) new ResizeObserver(() => { measuredFor = ""; }).observe(heroText);
  const place = () => {
    if (measuredFor !== W + "x" + H) {
      measuredFor = W + "x" + H;
      textRight = Math.max(0, ...Array.from(document.querySelectorAll(".hero-text, .story .step"))
        .map((el) => el.getBoundingClientRect().right));
      bandTop = (document.querySelector(".nav")?.offsetHeight || 56) + 8;
      bandBottom = heroText ? heroText.getBoundingClientRect().top + scrollY - 16 : H * 0.5;
    }
    if (portrait.matches) {
      const room = Math.max(bandBottom - bandTop, H * 0.22);
      return { size: Math.min(W * 0.74, room), cx: W / 2, cy: bandTop + room / 2 };
    }
    const room = W - textRight - 24;
    const size = Math.min(Math.min(W, H) * 0.66, room * 0.92);
    const cx = Math.max(W * 0.7, textRight + 24 + room / 2);
    return { size, cx, cy: H * 0.52 };
  };
  const ease = (x) => (x < 0.5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2);

  function lerpColor(c1, c2, t) {
    const p = (c) => c.match(/\d+/g).map(Number);
    const hex = (c) => c.startsWith("#") ? [1, 3, 5].map((k) => parseInt(c.slice(k, k + 2), 16)) : p(c);
    const [r1, g1, b1] = hex(c1), [r2, g2, b2] = hex(c2);
    return `rgb(${Math.round(r1 + (r2 - r1) * t)},${Math.round(g1 + (g2 - g1) * t)},${Math.round(b1 + (b2 - b1) * t)})`;
  }

  let last = performance.now();
  function step(now) {
    const dt = Math.min((now - last) / 16.7, 30); // frame-rate independent, even when throttled
    last = now;
    const { a, b, t, past } = frameTarget();
    const { size, cx, cy } = place();
    const k = ease(t);
    const bulge = Math.sin(Math.PI * t); // scatter in the middle of a transition
    // Petals scale with the shape, so a small shape still reads as a shape rather than as grain.
    const scale = past ? (small() ? 0.7 : 1) : Math.min(Math.max(size / 480, 0.55), 1);
    ctx.clearRect(0, 0, W, H);
    const time = now / 1000;
    for (const p of petals) {
      let tx, ty, col;
      if (past || !SHAPES[a]) {
        // free fall, gently, after the story
        p.vy = (p.vy || 0.4 + Math.random() * 0.6);
        tx = p.x + Math.sin(time * 0.6 + p.seed) * 0.6;
        ty = p.y + p.vy * dt;
        if (ty > H + 20) { ty = -20; tx = Math.random() * W; }
        col = p.color;
        p.x = tx; p.y = ty;
      } else {
        const A = SHAPES[a][p.i], B = SHAPES[b][p.i];
        const ax = A[0] + (B[0] - A[0]) * k, ay = A[1] + (B[1] - A[1]) * k;
        const wob = reduce ? 0 : Math.sin(time * 1.3 + p.seed) * 0.004;
        tx = cx + (ax + wob) * size + p.sx * bulge * size * 1.1;
        ty = cy + (ay + wob) * size + p.sy * bulge * size * 0.9;
        col = t < 0.5 ? A[2] : B[2];
        // ease toward the target (gives the petals inertia)
        const f = reduce ? 1 : 1 - Math.pow(0.86, dt);
        p.x += (tx - p.x) * f;
        p.y += (ty - p.y) * f;
        p.color = lerpColor(p.color, col, 0.15);
      }
      p.rot += p.spin * dt * (1 + bulge * 3);
      ctx.save();
      ctx.translate(p.x, p.y);
      ctx.rotate(p.rot);
      ctx.fillStyle = p.color;
      ctx.globalAlpha = past ? 0.35 : 0.95;
      ctx.beginPath();
      // a petal: rounded tip, narrow base
      const s = p.size * scale;
      ctx.moveTo(0, -s);
      ctx.bezierCurveTo(s * 0.9, -s * 0.8, s * 0.7, s * 0.7, 0, s);
      ctx.bezierCurveTo(-s * 0.7, s * 0.7, -s * 0.9, -s * 0.8, 0, -s);
      ctx.fill();
      ctx.restore();
    }
    requestAnimationFrame(step);
  }
  requestAnimationFrame(step);
  if (location.search.includes("debug")) window.__petals = { petals, SHAPES, frameTarget, place, settle };
})();
