# Namelia download site

Static page (based on Castor's site): `public/index.html`, `style.css`, `site.js`, `assets/`.
It reads the latest GitHub Release of Methurcoder/Namelia in the browser and shows the right
download for the visitor's OS. Japanese is in the HTML, English in `site.js` (`EN`).

- Videos: `public/assets/promo-*.mp4`, `first-launch-windows-*.mp4` (and `first-launch-mac-*.mp4`
  once it exists — the Mac card shows it automatically). Re-render with `promo/make_videos.py`.
- Preview: `python3 -m http.server 8793 --directory public`
- Publish to https://namelia.arils.jp/ : `npx wrangler deploy` (Cloudflare account with arils.jp).
