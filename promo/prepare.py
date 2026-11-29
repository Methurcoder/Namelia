"""Crop / mask raw screenshots into promo/src (no user names or other apps' paths).

    python3 promo/prepare.py <raw-footage-dir> <test-media-dir>

The raw footage (screen captures from a real Mac and a real Windows PC) is not committed;
only the masked crops written to promo/src are.
"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter

RAW = Path(sys.argv[1])
TEST = Path(sys.argv[2]) if len(sys.argv) > 2 else None
OUT = Path(__file__).parent / "src"
OUT.mkdir(exist_ok=True)


def load(rel):
    return Image.open(RAW / rel).convert("RGB")


def blur(im, box, r=10):
    region = im.crop(box).filter(ImageFilter.GaussianBlur(r))
    im.paste(region, box)


def cover(im, box, color):
    ImageDraw.Draw(im).rectangle(box, fill=color)


def save(im, name, max_side=None):
    if max_side and max(im.size) > max_side:
        im = im.copy()
        im.thumbnail((max_side, max_side), Image.LANCZOS)
    im.save(OUT / f"{name}.png")
    print(name, im.size)


# ---------------------------------------------------------------- macOS
ctx = load("mac/2026-11-30_Nameliaで名前を付ける.tiff")  # 3600x2260 (Retina)
s = ctx.width / 1600
# file list + context menu, without the sidebar (it shows the account name)
save(ctx.crop((int(160 * s), int(80 * s), int(1600 * s), int(905 * s))), "mac_context_menu", 2200)
after = load("mac/2026-11-30_•オレンジ.tiff")
a = after.crop((int(160 * s), int(80 * s), int(1600 * s), int(485 * s)))
# one row shows a Windows path with the account name: blur it
row_h = 17.75 * s
y0 = (240 - 80) * s - row_h / 2
blur(a, (0, int(y0), a.width, int(y0 + row_h)), 14)
save(a, "mac_after_list", 2200)

ren = load("mac/2026-11-30_2026-11-30_Windows_セキュリティから最新の保護.tiff")  # 1332x1436
save(ren, "mac_rename_dialog")
save(load("mac/2026-11-30_Claude.png"), "mac_search")
save(load("mac/2026-11-30_ファイルの名前を付け直す.tiff"), "mac_menu")
save(load("mac/2026-11-30_新しい画像・動画に自動で名前を付ける.tiff"), "mac_settings")
save(load("mac/2026-11-30_スクショ.tiff"), "mac_menubar")

# ---------------------------------------------------------------- Windows
W = "windows/"
save(load(W + "2026-11-29_Microsoft_Defender_SmartScreen.png"), "win_smartscreen_1")
save(load(W + "2026-11-29_アプリ：_Namelia.exe.png"), "win_smartscreen_2")
save(load(W + "2026-11-29_Namelia.png"), "win_guide")
save(load(W + "2026-11-30_Namelia_2.png"), "win_rename")
save(load(W + "2026-11-30_Namelia_設定画面.png"), "win_search")
save(load(W + "2026-11-30_スクショ_2.png"), "win_tray")
save(load(W + "2026-11-30_Windows_セキュリティ.png"), "win_cfa_toast")
save(load(W + "2026-11-30_Windows_セキュリティから最新の保護操作と推奨事項を表示し.png"), "win_history")
save(load(W + "2026-11-30_ランサムウェア_データの回復.png"), "win_ransomware")
ex = load(W + "2026-11-30_■_ai-video-editing.png")
save(ex.crop((160, 0, ex.width, 300)), "win_explorer")

allow = load(W + "2026-11-30_Namelia.exe.png")  # 1198x937
bg = allow.getpixel((620, 860))
card = allow.getpixel((620, 335))
# Hide the other apps (their names and user-folder paths) — keep Namelia.exe only.
for top, bottom in [(230, 298), (305, 372), (380, 446), (454, 520), (528, 595), (677, 743), (751, 817)]:
    cover(allow, (352, top, 895, bottom), bg)
cover(allow, (370, 637, 890, 660), card)  # Namelia's path (contains the account name)
ImageDraw.Draw(allow).text((373, 640), "…\\Namelia-Windows-x64", fill=(200, 200, 200))
save(allow, "win_allow_list")

# ---------------------------------------------------------------- thumbnails for the animated list
if TEST:
    for src, name in [
        ("Screenshot 2026-11-29 at 10.11.12.png", "t_invoice"),
        ("IMG_5501.jpg", "t_receipt"),
        ("スクリーンショット 2026-11-28 9.00.00.png", "t_memo"),
        ("DSC09876.jpg", "t_food"),
    ]:
        p = TEST / src
        if p.exists():
            im = Image.open(p).convert("RGB")
            im.thumbnail((240, 240))
            im.save(OUT / f"{name}.png")
    smart = load(W + "2026-11-29_Microsoft_Defender_SmartScreen.png")
    smart.thumbnail((240, 240))
    smart.save(OUT / "t_smartscreen.png")
