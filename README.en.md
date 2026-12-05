# Namelia

English | [日本語](README.md)

A **fully local** resident app for macOS and Windows that names your images, videos, documents and recordings automatically and lets you find them in plain words.
The engine is written in Rust. The UI is Swift on macOS (menu bar, settings, search, Finder integration) and Rust/egui on Windows (system tray, settings, search, Explorer integration).
Names come from LiquidAI's generative models **LFM2.5-VL-450M** (lightweight, default) or **LFM3-Omni-2B**, which write a short title from a photo or from video frames. When Omni analyzes a video it also listens to the audio. PDF, Word, PowerPoint, Excel and audio files can be named too. Search uses **d1-omni-600M** (lightweight, default) or **d1-2B**.

## macOS (Apple silicon, macOS 15 or later)

Unzip `Namelia-macOS.zip` and move `Namelia.app` to Applications. Nothing else needs to be installed.

- llama.cpp's `llama-server` (Metal build) is bundled in `Namelia.app/Contents/MacOS/llama/`. It is built from the b12844 source with the patch in `packaging/llama.cpp` (image encodings reused during search), together with `llama-export-lora` and `llama-quantize`, which merge the search adapter into d1 once
- OCR uses macOS Vision (Japanese + English), video frames AVFoundation, audio Core Audio (`afconvert`), and thumbnails / image conversion `sips` — all built into macOS
- `ffmpeg` is optional. With it, Namelia can also analyze formats Core Audio / AVFoundation cannot read (such as WebM) and convert more video formats (`brew install ffmpeg`)
- The naming and search models are each downloaded from Hugging Face the first time they are used. After that, Namelia works offline

## Windows

On Windows 10/11 (x64), extract `Namelia-Windows-x64.zip` and open `Namelia.exe`.
The bundled inference engine runs without the Visual C++ runtime. In a build that bundles the official llama.cpp release (`NAMELIA_OFFICIAL_LLAMA=1`), if the runtime (x64) is missing, Namelia asks on first launch whether to download it. If you agree, the [official Microsoft download](https://aka.ms/vc14/vc_redist.x64.exe) opens; run the installer once it has downloaded.

- A CPU build of llama.cpp is bundled: the b12844 source with the patch in `packaging/llama.cpp` (image encodings reused during a search), built with MinGW, plus `llama-export-lora.exe` and `llama-quantize.exe`, which merge the search adapter into d1 once. It runs on **RAM only**, without a GPU (about 2 GB while d1-2B is in use), so it works as-is on machines with 4 GB of VRAM. To use a GPU, set the absolute path of a CUDA / Vulkan `llama-server.exe` under Settings › Models and turn GPU on.
- OCR uses Windows.Media.Ocr and video frames Windows Media Foundation. With FFmpeg installed, Omni can also analyze video audio, and videos can be converted between formats.
- On first launch, Namelia registers the Explorer right-click items 「Nameliaで名前を付ける…」 (name with Namelia) and 「Nameliaで元の名前に戻す」 (restore the original name) and `namelia://` (HKCU only; no administrator rights needed).
- Ctrl + Alt + N opens search.
- By default it watches Desktop, Downloads, Pictures\Screenshots and Videos\Screen Recordings.
- `namelia-cli.exe` is the command-line version. NTFS is case-insensitive, so it is named differently from `Namelia.exe`.

## Development

```bash
cargo test --features gui                       # unit tests
cargo run --features gui --bin namelia-gui      # run the Windows UI on macOS (for development)
brew install mingw-w64                          # prepare for cross-building Windows
scripts/package-windows.sh                      # dist/Namelia-Windows-x64.zip
scripts/package-macos.sh --preview              # dist/Namelia-macOS-Preview.zip
scripts/update-distribution.sh 1.0.0            # fill the Homebrew cask / winget manifests from dist/
```

`scripts/package-windows.sh` cross-builds llama.cpp from source with MinGW once, through `scripts/build-engine-windows.sh`, into `dist/cache/` (needs CMake, and the network to fetch BoringSSL). With `NAMELIA_OFFICIAL_LLAMA=1` it bundles the official release binaries instead (no image reuse; the adapter is loaded with `--lora`; needs the Visual C++ runtime).

The official Windows ZIP and macOS preview include **Check for Updates** in Settings. Choosing the update and restart button reuses bundled files that are already up to date. Namelia verifies and downloads the full release when a delta cannot be applied. On Windows, keep the extracted `Namelia-Windows-x64` folder intact. For package manager installs, use the original package manager to update.

Run the `release` workflow manually against the release tag to attach the Windows ZIP, Mac preview ZIP, and `Namelia-update.json` to a draft release. It also attaches a delta ZIP when the previous published ZIP is available and the delta saves bandwidth. For locally built releases, run `python3 scripts/package-update.py --help` and attach the generated update assets alongside the ZIPs. Use the same version in the Git tag, `Cargo.toml`, and Xcode's `MARKETING_VERSION`.

During development, set `NAMELIA_HOME` to keep settings and the database in a separate folder. Otherwise watching starts with the settings you actually use.

## Building and installing on macOS

```bash
scripts/build-app.sh --install   # build Namelia.app and install it to /Applications (needs Xcode)
open /Applications/Namelia.app
```

You can also open `app/Namelia.xcodeproj` in Xcode and build it there. The Rust engine is built automatically and embedded as `Contents/MacOS/namelia-engine`; `scripts/build-app.sh` also bundles `llama-server`, built once from source into `dist/cache/` by `scripts/build-engine-macos.sh` (needs CMake, and the network to fetch BoringSSL). With `NAMELIA_OFFICIAL_LLAMA=1` it bundles the official release binaries instead (no image reuse; the adapter is loaded with `--lora`).

### Mac distribution zip

To make the public `Namelia-macOS.zip`, the Mac needs a Developer ID Application certificate and a [notarytool keychain profile](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow) created beforehand.

```bash
NAMELIA_DEVELOPER_ID='Developer ID Application: …' \
NAMELIA_NOTARY_PROFILE='namelia-notary' \
scripts/package-macos.sh --release
```

This signs the bundled llama.cpp libraries, the Rust engine and the app, staples Apple's notarization ticket to the app, and then creates `dist/Namelia-macOS.zip`. After downloading, unzip it and move the app to Applications. The development `Namelia-macOS-Preview.zip` is ad-hoc signed, so Gatekeeper may block it from opening.

## Using the app

| Where | What you can do |
|---|---|
| Open the app from the Dock / Finder | Getting-started guide, tidy a folder, pick files to rename, search, settings |
| Menu bar icon | Status, search, rename files, tidy a folder, change history, undo the last change, pause, guide, settings, quit |
| Tidy a folder | Lists the machine-named files in a folder with the names AI suggests, and renames only the ones you check (nothing changes until then) |
| Change history | Every rename and conversion Namelia made; undo with one click or show in Finder |
| Settings window | Watched folders, automatic naming, name language and format (templates such as `{date}_{name}` and the word separator), naming and search models, format conversion (on by default; originals are backed up), search, training data, open at login |
| Right-click in Finder | **Rename with Namelia…** (pick a suggestion or type your own), **Restore Original Name with Namelia** |
| Shortcuts.app | **Rename with Namelia** (name files) |
| URL | `namelia://search?q=beach photo`, `namelia://rename?path=/path/to/file`, `namelia://settings` (handy for Raycast / Alfred keywords) |

In search you can filter by folder (including subfolders) and by kind (images, videos, documents, audio). Results can be sorted by relevance or by name (ascending / descending).

If the items do not appear in Finder's right-click menu, turn on Namelia's entries under System Settings → Keyboard → Keyboard Shortcuts → Services → Files and Folders.

The macOS app follows your preferred language for its Japanese and English interface. Change the language of generated names in **Settings → Naming → Filename language**. Search accepts both Japanese and English.

## Command line

**Install the namelia command** in **Settings → General** creates `~/.local/bin/namelia`.

| Command | What it does |
|---|---|
| `namelia name FILE… [--apply] [-v]` | Show proposed names (`--apply` renames, `-v` shows details) |
| `namelia rename FILE --to NAME` | Rename to a given name (recorded in history, can be undone) |
| `namelia search "starbucks receipt" [--folder DIR] [--media image\|video\|document\|audio] [--open N]` | Natural-language search (Japanese / English) |
| `namelia scan DIR [--all] [--json]` | List files that could be renamed (for a bulk dry run; `--all` includes human-made names) |
| `namelia restore FILE…` / `--last N` / `--id ID` | Restore the original name (and original data for converted files). `--id` undoes one history entry and later changes to that file |
| `namelia history [-n N] [--json]` | Change history |
| `namelia convert FILE EXT` | Convert manually (the original goes to backups) |
| `namelia mode standard\|advanced` | d1-omni-600M ⇄ d1-2B |
| `namelia config show\|set KEY VALUE` | Settings (`~/Library/Application Support/Namelia/config.toml`) |
| `namelia sft stats\|export OUT.jsonl` | Inspect / export training data |
| `namelia ctl status\|pause\|resume` | Control the resident engine |

## How it works

1. **Images, videos, documents, audio**: photos use the image itself; videos use a representative frame and a closing frame. OCR text and any audio Omni can hear are passed along as supporting evidence. PDFs use the first-page image and text, Word / PowerPoint / Excel their body text, and audio its embedded title or, if there is none, what is said in the recording. Files whose names other programs depend on — JSON, JSONL, CSV, config files, code — are never renamed.
2. **Naming**: the naming model writes a short title. Recognized chat screenshots and product title cards also have dedicated rules.
3. **Manual review**: if no title can be generated, Namelia shows reference candidates from d1 and OCR and holds off on renaming that file automatically.
4. **Search** combines literal filename/OCR matching with multilingual E5 similarity. For ambiguous queries, d1 checks up to five leading candidates.
   - Semantic search stores vectors derived from file names, generated name suggestions, and optionally saved OCR in the local SQLite database. The model downloads on first use (about 130 MB). The first search indexes part of the library. While the app is running, the rest is indexed in the background and may be missing from results until indexing completes.
   - Turning off semantic search in Settings restores the legacy d1 search. Existing vectors stay on the device.
5. **Avoiding collisions and duplicates**:
   - On a name collision, `_2` etc. is appended. Overwriting cannot happen thanks to `renamex_np(RENAME_EXCL)`.
   - Files with identical content (same blake3 hash) reuse the earlier judgment (0 s of inference).
6. **Safe format conversion**:
   1. The original is backed up with APFS clonefile (`backups/`, kept for 30 days).
   2. It is converted into a hidden temporary file.
   3. Magic bytes, decodability and duration are verified.
   4. If everything checks out, the file is replaced atomically.
   5. On failure, the temporary file is removed, the extension is set back to match the real content, and you are notified.
7. **Identity**: files are tracked by (dev, inode, birthtime), so original names can be restored even after a rename or move.

## Early measurements (Apple silicon Mac, 10 synthetic test images)

| | Standard d1-omni-600M (Q8_0) | Advanced d1-2B (Q4_K_M) |
|---|---|---|
| Naming speed (after load) | images 0.2–0.4 s, videos 0.6–0.8 s | images 0.5–0.8 s, videos 1.6 s |
| Search speed (after load) | 0.3–0.5 s | 0.6–1.2 s |
| Memory while loaded (llama-server) | about 0.8–0.9 GB | about 1.7 GB |
| Naming | picked the right subject in 7/7 images with text | same; also recognizes a food photo as "料理" (food) |
| Search (correct at rank 1) | 9/10 | 7/9 (weights and prompts were tuned on 600M, not yet optimized) |

- While idle, memory use is just the engine (15 MB) and the app. Models are unloaded automatically after 90 seconds without use.
- Neither model knows abbreviations such as "スタバ" (Starbucks).

## Supervised fine-tuning (SFT)

Your corrections are recorded automatically as local training data:

- You changed a name Namelia gave → the correct name
- You restored the original → a wrong candidate
- You opened a search result → relevant

`namelia sft export` writes them as JSONL in d1's question format (state / questions / answers). **Training itself never runs automatically.**
Edits to a name that describes a whole conversation are recorded as examples of choosing among naming candidates.

## License

Namelia itself is under the [MIT License](LICENSE). For bundled libraries and models, see the [third-party notices](packaging/THIRD_PARTY_NOTICES.txt).

See [DATA_LICENSES.md](DATA_LICENSES.md) for the image-search training data and experimental model terms.
