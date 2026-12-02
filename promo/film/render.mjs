// Render the promo film with headless Chrome (DevTools protocol, no npm packages) and ffmpeg.
//
//   node promo/film/render.mjs [ja|en] [--film promo|mac|win] [--still 12.5,20] [--fps 30] [--out FILE.mp4]
//
// promo → promo/out/film-<lang>.mp4; mac / win → promo/out/first-launch-{mac,windows}-<lang>.mp4
//
// --still writes PNG frames at the given times (for checking) instead of a video.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const lang = args.find((a) => a === "ja" || a === "en") || "ja";
const opt = (name, def) => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] : def; };
const fps = Number(opt("--fps", 30));
const stills = opt("--still", null);
const film = opt("--film", "promo");
const base = { promo: "film", mac: "first-launch-mac", win: "first-launch-windows" }[film];
if (!base) throw new Error(`unknown film: ${film}`);
const out = resolve(opt("--out", join(here, "..", "out", `${base}-${lang}.mp4`)));
const CHROME = process.env.CHROME || "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const port = 9400 + Math.floor(Math.random() * 400);

const profile = mkdtempSync(join(tmpdir(), "namelia-film-"));
const chrome = spawn(CHROME, [
  "--headless=new", `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
  "--hide-scrollbars", "--window-size=1920,1080", "--force-device-scale-factor=1", "--allow-file-access-from-files", "about:blank",
], { stdio: "ignore" });
const cleanup = () => { try { chrome.kill(); } catch {} try { rmSync(profile, { recursive: true, force: true }); } catch {} };
process.on("exit", cleanup);

async function target() {
  for (let i = 0; i < 100; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      const page = list.find((t) => t.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Chrome did not start");
}

const ws = new WebSocket(await target());
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let nextId = 1;
const pending = new Map();
const events = [];
ws.addEventListener("message", (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve: ok, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    msg.error ? reject(new Error(msg.error.message)) : ok(msg.result);
  } else if (msg.method) events.push(msg);
});
const send = (method, params = {}) => new Promise((ok, reject) => {
  const id = nextId++;
  pending.set(id, { resolve: ok, reject });
  ws.send(JSON.stringify({ id, method, params }));
});
const evaluate = async (expression) => {
  const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
  return r.result.value;
};

await send("Page.enable");
await send("Runtime.enable");
await send("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
const url = pathToFileURL(join(here, "index.html")).href + `?lang=${lang}&film=${film}&render=1`;
await send("Page.navigate", { url });
for (let i = 0; i < 200 && !events.some((e) => e.method === "Page.loadEventFired"); i++) await new Promise((r) => setTimeout(r, 50));
const errors = events.filter((e) => e.method === "Runtime.exceptionThrown");
if (errors.length) throw new Error(errors[0].params.exceptionDetails.exception?.description);
const total = await evaluate("window.__total");

async function shot(T, format) {
  await evaluate(`window.__seek(${T})`);
  const { data } = await send("Page.captureScreenshot", { format, quality: format === "jpeg" ? 94 : undefined, optimizeForSpeed: true });
  return Buffer.from(data, "base64");
}

if (stills) {
  const dir = join(here, "..", "out", "stills");
  mkdirSync(dir, { recursive: true });
  for (const t of stills.split(",").map(Number)) {
    const f = join(dir, `${film}-${lang}-${t.toFixed(2)}.png`);
    writeFileSync(f, await shot(t, "png"));
    console.log(f);
  }
} else {
  mkdirSync(dirname(out), { recursive: true });
  const frames = Math.round(total * fps);
  const ff = spawn("ffmpeg", ["-v", "error", "-y", "-f", "image2pipe", "-framerate", String(fps), "-c:v", "mjpeg", "-i", "-",
    "-c:v", "libx264", "-preset", "slow", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart", out], { stdio: ["pipe", "inherit", "inherit"] });
  const t0 = Date.now();
  for (let i = 0; i < frames; i++) {
    const buf = await shot(i / fps, "jpeg");
    if (!ff.stdin.write(buf)) await new Promise((r) => ff.stdin.once("drain", r));
    if (i % 90 === 0) process.stdout.write(`\r${i}/${frames} frames (${((Date.now() - t0) / 1000).toFixed(0)}s)`);
  }
  ff.stdin.end();
  await new Promise((r) => ff.on("close", r));
  console.log(`\n${out} (${total.toFixed(1)}s, ${frames} frames)`);
}
ws.close();
cleanup();
process.exit(0);
