"""Render Namelia's promo and first-launch videos (PIL frames -> ffmpeg).

    python3 promo/make_videos.py [promo|windows|all] [ja|en|all]

Inputs: promo/src (masked crops made by prepare.py). Outputs: promo/out/*.mp4
Style follows Castor's site videos: light promo (1080x1080) and night-purple step guides (1920x1080).
"""
import math
import subprocess
import sys
from functools import lru_cache
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).parent
SRC = ROOT / "src"
OUT = ROOT / "out"
OUT.mkdir(exist_ok=True)
FPS = 30

FONT_B = "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc"
FONT_M = "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc"
FONT_R = "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc"

INK = (22, 24, 34)
INK2 = (96, 100, 118)
ACCENT = (74, 99, 230)
GOLD = (231, 169, 59)
WHITE = (255, 255, 255)


# ---------------------------------------------------------------- helpers
def ease(x):  # ease-out cubic
    x = min(max(x, 0.0), 1.0)
    return 1 - (1 - x) ** 3


def ease_io(x):
    x = min(max(x, 0.0), 1.0)
    return 3 * x * x - 2 * x * x * x


def seg(t, a, b):
    return min(max((t - a) / (b - a), 0.0), 1.0) if b > a else float(t >= a)


@lru_cache(None)
def font(size, weight="b"):
    return ImageFont.truetype({"b": FONT_B, "m": FONT_M, "r": FONT_R}[weight], size)


@lru_cache(None)
def img(name):
    return Image.open(SRC / f"{name}.png").convert("RGBA")


@lru_cache(None)
def scaled(name, w, h=None):
    im = img(name)
    if h is None:
        h = round(im.height * w / im.width)
    return im.resize((w, h), Image.LANCZOS)


@lru_cache(None)
def round_mask(w, h, r):
    m = Image.new("L", (w * 2, h * 2), 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, w * 2 - 1, h * 2 - 1), r * 2, fill=255)
    return m.resize((w, h), Image.LANCZOS)


@lru_cache(None)
def shadow(w, h, r, blur, alpha):
    pad = blur * 3
    s = Image.new("RGBA", (w + pad * 2, h + pad * 2), (0, 0, 0, 0))
    ImageDraw.Draw(s).rounded_rectangle((pad, pad + blur // 2, pad + w, pad + h + blur // 2), r, fill=(10, 12, 40, alpha))
    return s.filter(ImageFilter.GaussianBlur(blur)), pad


def paste_card(canvas, im, x, y, r=18, alpha=1.0, shade=True, blur=22, shade_alpha=70):
    """Paste `im` with rounded corners and a soft shadow at (x, y)."""
    w, h = im.size
    if alpha <= 0:
        return
    if shade:
        s, pad = shadow(w, h, r, blur, shade_alpha)
        if alpha < 1:
            s = s.copy()
            s.putalpha(s.getchannel("A").point(lambda v: int(v * alpha)))
        canvas.alpha_composite(s, (int(x - pad), int(y - pad)))
    m = round_mask(w, h, r)
    if im.mode == "RGBA":
        from PIL import ImageChops
        m = ImageChops.multiply(m, im.getchannel("A"))
    if alpha < 1:
        m = m.point(lambda v: int(v * alpha))
    layer = im.convert("RGBA")
    layer.putalpha(m)
    canvas.alpha_composite(layer, (int(x), int(y)))


def place(canvas, name, cx, cy, width, t_in=1.0, rise=40, r=16, scale=1.0, alpha=1.0, shade=True):
    """Show image `name` centred at (cx, cy) with an entrance animation (t_in 0..1)."""
    e = ease(t_in)
    w = max(2, int(width * scale * (0.96 + 0.04 * e)))
    im = scaled(name, w)
    paste_card(canvas, im, cx - im.width / 2, cy - im.height / 2 + (1 - e) * rise, r=r, alpha=alpha * e, shade=shade)
    return (cx - im.width / 2, cy - im.height / 2 + (1 - e) * rise, im.width / img(name).width)


def rich_line(draw, x, y, text, size, color, accent, weight="b", anchor="l"):
    """Draw a line where [bracketed] parts use the accent colour."""
    f = font(size, weight)
    parts, cur, on = [], "", False
    for ch in text:
        if ch in "[]":
            if cur:
                parts.append((cur, on))
            cur, on = "", ch == "["
        else:
            cur += ch
    if cur:
        parts.append((cur, on))
    total = sum(draw.textlength(p, font=f) for p, _ in parts)
    if anchor == "c":
        x -= total / 2
    for p, a in parts:
        draw.text((x, y), p, font=f, fill=accent if a else color)
        x += draw.textlength(p, font=f)


def text_block(canvas, lines, cy, size, color, accent=ACCENT, t_in=1.0, weight="b", gap=1.28, cx=None):
    """Centred multi-line text with fade + rise."""
    e = ease(t_in)
    if e <= 0:
        return
    layer = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    cx = canvas.width / 2 if cx is None else cx
    lh = size * gap
    y0 = cy - lh * len(lines) / 2 + (1 - e) * 24
    for i, ln in enumerate(lines):
        rich_line(d, cx, y0 + i * lh, ln, size, color, accent, weight, anchor="c")
    if e < 1:
        layer.putalpha(layer.getchannel("A").point(lambda v: int(v * e)))
    canvas.alpha_composite(layer)


def ring(canvas, box, t, color=GOLD, width=5, pad=8, r=12):
    """Pulsing highlight around `box` (canvas coords)."""
    if t <= 0:
        return
    e = ease(t)
    pulse = 0.5 + 0.5 * math.sin(t * 7)
    x0, y0, x1, y1 = box
    layer = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    g = pad + 6 * (1 - e)
    d.rounded_rectangle((x0 - g, y0 - g, x1 + g, y1 + g), r, outline=color + (int(255 * e),), width=width)
    glow = layer.filter(ImageFilter.GaussianBlur(8))
    glow.putalpha(glow.getchannel("A").point(lambda v: int(v * (0.5 + 0.5 * pulse))))
    canvas.alpha_composite(glow)
    canvas.alpha_composite(layer)


# ---------------------------------------------------------------- backgrounds
@lru_cache(None)
def light_bg(w, h):
    bg = Image.new("RGBA", (w, h))
    d = ImageDraw.Draw(bg)
    for y in range(h):
        k = y / h
        d.line([(0, y), (w, y)], fill=(int(248 - 8 * k), int(249 - 7 * k), int(253 - 3 * k), 255))
    glow = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((-w * 0.2, -h * 0.25, w * 0.6, h * 0.35), fill=(150, 170, 255, 70))
    gd.ellipse((w * 0.5, h * 0.65, w * 1.2, h * 1.25), fill=(255, 210, 140, 55))
    bg.alpha_composite(glow.filter(ImageFilter.GaussianBlur(120)))
    return bg


@lru_cache(None)
def night_bg(w, h):
    bg = Image.new("RGBA", (w, h))
    d = ImageDraw.Draw(bg)
    for y in range(h):
        k = y / h
        d.line([(0, y), (w, y)], fill=(int(22 + 30 * k), int(24 + 12 * k), int(78 + 50 * k), 255))
    glow = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((w * 0.55, h * 0.45, w * 1.25, h * 1.35), fill=(190, 110, 255, 120))
    gd.ellipse((-w * 0.25, -h * 0.4, w * 0.45, h * 0.45), fill=(90, 120, 255, 90))
    bg.alpha_composite(glow.filter(ImageFilter.GaussianBlur(160)))
    return bg


def sparkles(canvas, t, color, n=14, seed=3):
    d = ImageDraw.Draw(canvas)
    w, h = canvas.size
    for i in range(n):
        x = (math.sin(i * 12.9898 + seed) * 43758.5453) % 1 * w
        y = (math.sin(i * 78.233 + seed) * 12345.678) % 1 * h
        s = 3 + (i % 4) * 2
        a = int(110 + 90 * math.sin(t * 1.4 + i))
        c = color + (max(0, a),)
        d.polygon([(x, y - s * 2), (x + s * 0.4, y), (x, y + s * 2), (x - s * 0.4, y)], fill=c)
        d.polygon([(x - s * 2, y), (x, y + s * 0.4), (x + s * 2, y), (x, y - s * 0.4)], fill=c)


def chip(canvas, n, text, t_in, y=None):
    """Castor-style step chip: white pill with a numbered dot (n may be None)."""
    e = ease(t_in)
    if e <= 0:
        return
    f = font(34, "b")
    d0 = ImageDraw.Draw(canvas)
    tw = d0.textlength(text, font=f)
    dot = 52 if n is not None else 0
    w = int(tw + dot + 64)
    h = 74
    x = canvas.width / 2 - w / 2
    y = (canvas.height - 120 if y is None else y) + (1 - e) * 30
    layer = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    d.rounded_rectangle((x, y, x + w, y + h), h / 2, fill=(255, 255, 255, 245))
    tx = x + 32
    if n is not None:
        d.ellipse((x + 14, y + 11, x + 66, y + 63), fill=ACCENT)
        d.text((x + 40, y + 37), str(n), font=font(30, "b"), fill=WHITE, anchor="mm")
        tx = x + 82
    d.text((tx, y + h / 2), text, font=f, fill=INK, anchor="lm")
    s = layer.filter(ImageFilter.GaussianBlur(14))
    s.putalpha(s.getchannel("A").point(lambda v: int(v * 0.35)))
    out = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    out.alpha_composite(s, (0, 8))
    out.alpha_composite(layer)
    if e < 1:
        out.putalpha(out.getchannel("A").point(lambda v: int(v * e)))
    canvas.alpha_composite(out)


# ---------------------------------------------------------------- timeline
class Scene:
    def __init__(self, dur, draw):
        self.dur, self.draw = dur, draw


def render(path, size, scenes, bg, xfade=0.4):
    w, h = size
    starts, t = [], 0.0
    for s in scenes:
        starts.append(t)
        t += s.dur - xfade
    total = t + xfade
    n = int(total * FPS)
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{w}x{h}", "-r", str(FPS),
           "-i", "-", "-c:v", "libx264", "-preset", "slow", "-crf", "18", "-pix_fmt", "yuv420p",
           "-movflags", "+faststart", str(path)]
    p = subprocess.Popen(cmd, stdin=subprocess.PIPE)
    for i in range(n):
        tt = i / FPS
        frame = bg(tt)
        layers = []
        for s, st in zip(scenes, starts):
            lt = tt - st
            if -1e-6 <= lt <= s.dur:
                a = min(seg(lt, 0, xfade) if st > 0 else 1.0, 1 - seg(lt, s.dur - xfade, s.dur) if st + s.dur < total - 1e-6 else 1.0)
                layers.append((s, lt, a))
        for s, lt, a in layers:
            layer = Image.new("RGBA", (w, h), (0, 0, 0, 0))
            s.draw(layer, lt)
            if a < 1:
                layer.putalpha(layer.getchannel("A").point(lambda v, a=a: int(v * a)))
            frame.alpha_composite(layer)
        p.stdin.write(frame.convert("RGB").tobytes())
    p.stdin.close()
    p.wait()
    print(f"{path.name}: {total:.1f}s")


# ---------------------------------------------------------------- promo (1080x1080)
T = {
    "ja": {
        "hook": ["スクショの名前、", "そのままにしていませんか？"],
        "morph": ["AI が中身を見て、", "[名前を付ける]"],
        "right": ["右クリックで、[名前を付け直す]"],
        "right_sub": "候補から選ぶか、自分で入力",
        "search": ["ことばで[探せる]"],
        "search_sub": "日本語でも English でも",
        "undo": ["間違えても、すぐ[元どおり]"],
        "undo_sub": "変更はいつでも取り消せます",
        "both": ["Mac でも [Windows] でも"],
        "both_sub": "GPU がなくても、すべて PC の中で動きます",
        "tag": "AI が名前を付けて、ことばで探せる。",
        "folder": "デスクトップ",
    },
    "en": {
        "hook": ["Still stuck with", "“Screenshot 2026-…”?"],
        "morph": ["AI reads what’s inside", "and [names it]"],
        "right": ["Right-click to [rename]"],
        "right_sub": "Pick a suggestion or type your own",
        "search": ["[Find it] in plain words"],
        "search_sub": "In English or Japanese",
        "undo": ["Changed your mind? [Undo]"],
        "undo_sub": "Every rename can be reverted",
        "both": ["On Mac and [Windows]"],
        "both_sub": "Runs entirely on your PC — no GPU needed",
        "tag": "AI names your files. Words find them.",
        "folder": "Desktop",
    },
}

ROWS = [
    ("t_invoice", "Screenshot 2026-11-29 at 10.11.12.png", "2026-11-29_ご請求書.png"),
    ("t_receipt", "IMG_5501.jpg", "2026-11-29_スターバックス_コーヒー.jpg"),
    ("t_devday", "画面収録 2026-11-03 15.08.50.mov", "2026-11-03_OpenAI_DevDay_2026_Sam_Altman.mov"),
    ("t_memo", "スクリーンショット 2026-11-28 9.00.00.png", "2026-11-28_会議メモ_新製品ローンチ計画.png"),
    ("t_smartscreen", "スクリーンショット 2026-11-29 235838.png", "2026-11-29_Microsoft_Defender_SmartScreen.png"),
]


def file_list(canvas, t, morph_t, lang, top=430):
    """Finder-like card; rows switch from the old to the new name as morph_t goes 0..1."""
    W = canvas.width
    x0, x1 = 70, W - 70
    rh = 92
    h = 70 + rh * len(ROWS) + 20
    e = ease(t)
    y0 = top + (1 - e) * 40
    layer = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    paste_card(layer, Image.new("RGBA", (x1 - x0, h), (255, 255, 255, 255)), x0, y0, r=26, shade_alpha=55)
    d = ImageDraw.Draw(layer)
    for i, c in enumerate([(255, 95, 87), (254, 188, 46), (40, 200, 64)]):
        d.ellipse((x0 + 26 + i * 26, y0 + 26, x0 + 42 + i * 26, y0 + 42), fill=c)
    d.text((x0 + 120, y0 + 34), T[lang]["folder"], font=font(24, "m"), fill=INK2, anchor="lm")
    d.line([(x0, y0 + 66), (x1, y0 + 66)], fill=(232, 234, 240), width=2)
    for i, (thumb, old, new) in enumerate(ROWS):
        ry = y0 + 76 + i * rh
        th = scaled(thumb, 92, 68)
        paste_card(layer, th, x0 + 26, ry + 8, r=8, shade=False)
        local = seg(morph_t, i * 0.17, i * 0.17 + 0.28)
        tx = x0 + 140
        f = font(27, "m")
        if local < 0.5:
            a = 1 - ease(local * 2)
            d.text((tx, ry + 42 - (1 - a) * 18), old, font=f, fill=(110, 112, 125, int(255 * a)), anchor="lm")
        else:
            k = ease((local - 0.5) * 2)
            shown = new[: max(1, int(len(new) * k))]
            tw = d.textlength(new, font=f)
            hl = 1 - seg(morph_t, i * 0.17 + 0.32, i * 0.17 + 0.62)
            if hl > 0:
                d.rounded_rectangle((tx - 10, ry + 20, tx + tw + 10, ry + 64), 12, fill=(225, 232, 255, int(255 * hl)))
            d.text((tx, ry + 42 + (1 - k) * 12), shown, font=f, fill=INK, anchor="lm")
            if k >= 1 and hl > 0:
                sx = tx + tw + 30
                sparkle_star(d, sx, ry + 42, 12 * hl, GOLD)
        if i < len(ROWS) - 1:
            d.line([(tx, ry + rh - 2), (x1 - 30, ry + rh - 2)], fill=(240, 241, 246), width=2)
    canvas.alpha_composite(layer)


def sparkle_star(d, x, y, s, color):
    if s <= 0:
        return
    d.polygon([(x, y - s * 2), (x + s * 0.45, y), (x, y + s * 2), (x - s * 0.45, y)], fill=color)
    d.polygon([(x - s * 2, y), (x, y + s * 0.45), (x + s * 2, y), (x, y - s * 0.45)], fill=color)


def promo_scenes(lang):
    L = T[lang]

    def hook(c, t):
        text_block(c, L["hook"], 230, 64, INK, t_in=seg(t, 0.1, 0.8))
        file_list(c, seg(t, 0.3, 1.1), 0, lang)

    def morph(c, t):
        text_block(c, L["morph"], 230, 64, INK, t_in=seg(t, 0.0, 0.6))
        file_list(c, 1, seg(t, 0.5, 4.2) * 1.0, lang)

    def right(c, t):
        text_block(c, L["right"], 150, 60, INK, t_in=seg(t, 0, 0.6))
        text_block(c, [L["right_sub"]], 228, 32, INK2, weight="m", t_in=seg(t, 0.2, 0.8))
        # Finder context menu (real Mac capture): just the menu, enlarged
        menu = img("mac_context_menu").crop((930, 510, 1330, 1260))
        k = 400 / menu.width
        m = menu.resize((400, int(menu.height * k)), Image.LANCZOS)
        e = ease(seg(t, 0.2, 0.9))
        mx, my = 70, 300 + (1 - e) * 40
        paste_card(c, m, mx, my, r=20, alpha=e)
        # "Namelia で名前を付ける…" inside the crop
        ring(c, (mx + 25 * k, my + 679 * k, mx + 376 * k, my + 708 * k), seg(t, 1.0, 1.6), pad=6)
        # rename dialog slides in on the right
        dlg = img("mac_rename_dialog").crop((40, 25, 1292, 1060))
        dw = 540
        dd = dlg.resize((dw, int(dlg.height * dw / dlg.width)), Image.LANCZOS)
        e2 = ease(seg(t, 1.7, 2.5))
        paste_card(c, dd, 490 + (1 - e2) * 80, 330, r=18, alpha=e2, shade_alpha=90)

    def search(c, t):
        text_block(c, L["search"], 150, 64, INK, t_in=seg(t, 0, 0.6))
        text_block(c, [L["search_sub"]], 230, 32, INK2, weight="m", t_in=seg(t, 0.2, 0.8))
        e = ease(seg(t, 0.2, 1.0))
        zoom = 1 + 0.06 * ease_io(seg(t, 1.0, 4.0))
        w = int(940 * zoom)
        im = scaled("mac_search", w)
        x, y = 540 - w / 2, 320 + (1 - e) * 40
        paste_card(c, im, x, y, r=22, alpha=e, shade_alpha=90)
        k = w / img("mac_search").width
        ring(c, (x + 60 * k, y + 192 * k, x + 1525 * k, y + 250 * k), seg(t, 1.2, 1.8), pad=4)

    def undo(c, t):
        text_block(c, L["undo"], 170, 62, INK, t_in=seg(t, 0, 0.6))
        text_block(c, [L["undo_sub"]], 250, 32, INK2, weight="m", t_in=seg(t, 0.2, 0.8))
        e = ease(seg(t, 0.2, 1.0))
        w = 600
        im = scaled("mac_menu", w)
        k = w / img("mac_menu").width
        x, y = 540 - w / 2, 360 + (1 - e) * 40
        paste_card(c, im, x, y, r=24, alpha=e, shade_alpha=90)
        ring(c, (x + 10 * k, y + 252 * k, x + 452 * k, y + 292 * k), seg(t, 0.9, 1.5), pad=4)

    def both(c, t):
        text_block(c, L["both"], 160, 62, INK, t_in=seg(t, 0, 0.6))
        text_block(c, [L["both_sub"]], 240, 32, INK2, weight="m", t_in=seg(t, 0.2, 0.8))
        e1, e2 = ease(seg(t, 0.2, 1.0)), ease(seg(t, 0.6, 1.4))
        paste_card(c, scaled("mac_search", 620), 40, 380 + (1 - e1) * 40, r=18, alpha=e1, shade_alpha=80)
        paste_card(c, scaled("win_guide", 600), 440, 520 + (1 - e2) * 40, r=10, alpha=e2, shade_alpha=100)

    def end(c, t):
        e = ease(seg(t, 0.0, 0.8))
        s = int(300 * (0.85 + 0.15 * e))
        icon = img("icon").resize((s, s), Image.LANCZOS)
        a = icon.getchannel("A").point(lambda v: int(v * e))
        icon.putalpha(a)
        c.alpha_composite(icon, (540 - s // 2, 300 - s // 2 + int((1 - e) * 30)))
        text_block(c, ["Namelia"], 540, 92, INK, t_in=seg(t, 0.3, 1.0))
        text_block(c, [L["tag"]], 640, 36, INK2, weight="m", t_in=seg(t, 0.5, 1.2))
        text_block(c, ["[namelia.arils.jp]"], 760, 34, INK, t_in=seg(t, 0.8, 1.5), weight="m")
        text_block(c, ["macOS · Windows"], 830, 26, INK2, weight="r", t_in=seg(t, 1.0, 1.6))

    return [Scene(3.0, hook), Scene(5.2, morph), Scene(4.4, right), Scene(4.0, search), Scene(3.2, undo),
            Scene(3.6, both), Scene(3.6, end)]


def promo(lang):
    def bg(t):
        b = light_bg(1080, 1080).copy()
        sparkles(b, t, (150, 165, 230), n=12)
        return b
    render(OUT / f"promo-{lang}.mp4", (1080, 1080), promo_scenes(lang), bg)


# ---------------------------------------------------------------- first launch on Windows (1920x1080)
WT = {
    "ja": {
        "title": ["Windows で Namelia を初めて開くとき"],
        "title_sub": "最初の 1 回だけの手順です",
        "s1": "zip を展開して Namelia.exe を開く",
        "s2": "「詳細情報」をクリック",
        "s3": "「実行」をクリック",
        "s4": "通知領域に Namelia が入ります",
        "t2": ["名前を変えられないときは"],
        "t2_sub": "「コントロールされたフォルダー アクセス」がオンの場合",
        "s5": "通知「承認されていない変更がブロックされました」を開く",
        "s6": "保護の履歴で「デバイスで許可」",
        "s7": "または「アプリをコントロールされたフォルダー アクセスで許可する」",
        "s8": "「許可されたアプリを追加する」→ Namelia.exe",
        "end": ["準備完了です"],
        "end_sub": "あとは新しいスクショや動画に自動で名前が付きます",
    },
    "en": {
        "title": ["Opening Namelia on Windows for the first time"],
        "title_sub": "You only do this once",
        "s1": "Unzip and open Namelia.exe",
        "s2": "Click “More info”",
        "s3": "Click “Run anyway”",
        "s4": "Namelia lives in the notification area",
        "t2": ["If files can’t be renamed"],
        "t2_sub": "when “Controlled folder access” is on",
        "s5": "Open the “Unauthorized changes blocked” notification",
        "s6": "In Protection history, choose “Allow on device”",
        "s7": "Or: “Allow an app through Controlled folder access”",
        "s8": "“Add an allowed app” → Namelia.exe",
        "end": ["You’re all set"],
        "end_sub": "New screenshots and videos get named automatically",
    },
}


def windows_scenes(lang):
    L = WT[lang]
    CY = 470

    def title(lines, sub):
        def f(c, t):
            size = 76
            d = ImageDraw.Draw(c)
            while size > 40 and max(d.textlength(ln.replace("[", "").replace("]", ""), font=font(size)) for ln in lines) > 1600:
                size -= 2
            text_block(c, lines, 470, size, WHITE, accent=(255, 214, 140), t_in=seg(t, 0.1, 0.8))
            text_block(c, [sub], 580, 36, (210, 212, 240), weight="m", t_in=seg(t, 0.3, 1.0))
        return f

    def shot(name, width, n, text, box=None, extra=None):
        def f(c, t):
            x, y, k = place(c, name, 960, CY, width, t_in=seg(t, 0.0, 0.7), r=14)
            if box:
                ring(c, (x + box[0] * k, y + box[1] * k, x + box[2] * k, y + box[3] * k), seg(t, 0.9, 1.5))
            if extra:
                extra(c, t)
            chip(c, n, text, seg(t, 0.3, 0.9))
        return f

    def tray_extra(c, t):
        e = seg(t, 0.8, 1.4)
        x, y, k = place(c, "win_tray", 1560, 700, 520, t_in=e, r=12)
        ring(c, (x + 6 * k, y + 8 * k, x + 34 * k, y + 36 * k), seg(t, 1.4, 2.0), pad=4)

    def recent_extra(c, t):
        e = seg(t, 1.2, 1.8)
        x, y, k = place(c, "win_recent_blocked", 640, 360, 430, t_in=e, r=10)
        ring(c, (x + 25 * k, y + 58 * k, x + 192 * k, y + 88 * k), seg(t, 1.8, 2.4), pad=4)

    return [
        Scene(3.0, title(L["title"], L["title_sub"])),
        Scene(3.4, shot("win_explorer", 1300, 1, L["s1"], (12, 166, 610, 192))),
        Scene(3.2, shot("win_smartscreen_1", 760, 2, L["s2"], (20, 195, 85, 215))),
        Scene(3.2, shot("win_smartscreen_2", 760, 3, L["s3"], (324, 438, 384, 472))),
        Scene(3.8, shot("win_guide", 900, 4, L["s4"], None, tray_extra)),
        Scene(3.0, title(L["t2"], L["t2_sub"])),
        Scene(3.0, shot("win_cfa_toast", 720, 5, L["s5"])),
        Scene(3.6, shot("win_history", 1080, 6, L["s6"], (757, 521, 877, 553))),
        Scene(3.6, shot("win_ransomware", 1080, None, L["s7"], (367, 330, 622, 347))),
        Scene(4.0, shot("win_allow_list", 1080, None, L["s8"], (352, 175, 566, 218), recent_extra)),
        Scene(3.2, end_card(L["end"], L["end_sub"])),
    ]


def end_card(lines, sub):
    def f(c, t):
        e = ease(seg(t, 0, 0.8))
        s = int(220 * (0.85 + 0.15 * e))
        icon = img("icon").resize((s, s), Image.LANCZOS)
        icon.putalpha(icon.getchannel("A").point(lambda v: int(v * e)))
        c.alpha_composite(icon, (960 - s // 2, 330 - s // 2))
        text_block(c, lines, 560, 72, WHITE, t_in=seg(t, 0.3, 1.0))
        text_block(c, [sub], 660, 34, (210, 212, 240), weight="m", t_in=seg(t, 0.5, 1.2))
    return f


def windows(lang):
    def bg(t):
        b = night_bg(1920, 1080).copy()
        sparkles(b, t, (210, 214, 255), n=22, seed=7)
        return b
    render(OUT / f"first-launch-windows-{lang}.mp4", (1920, 1080), windows_scenes(lang), bg)


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else "all"
    langs = ["ja", "en"] if len(sys.argv) < 3 or sys.argv[2] == "all" else [sys.argv[2]]
    for lang in langs:
        if what in ("promo", "all"):
            promo(lang)
        if what in ("windows", "all"):
            windows(lang)
