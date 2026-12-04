#!/usr/bin/env python3
"""Create Namelia's GitHub release inventory and optional per-platform delta ZIPs."""
import argparse
import hashlib
import json
import plistlib
import re
import stat
import sys
import zipfile
from pathlib import Path

MANIFEST = "Namelia-update.json"
WINDOWS_MARKER = "Namelia-package-files.json"
PACKAGES = {
    "macos-arm64": ("Namelia-macOS-Preview.zip", "Namelia.app"),
    "windows-x64": ("Namelia-Windows-x64.zip", "Namelia-Windows-x64"),
}


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + "\n", encoding="utf-8")


def mark_windows(root):
    # The portable updater only replaces a directory containing shipped files.
    files = []
    for path in root.rglob("*"):
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise ValueError(f"Unexpected Windows package entry: {path}")
        if path.is_file() and path != root / WINDOWS_MARKER:
            files.append(path.relative_to(root).as_posix())
    write_json(root / WINDOWS_MARKER, sorted(files + [WINDOWS_MARKER]))


def inventory(archive, root, links):
    entries = {}
    prefix = root + "/"
    with zipfile.ZipFile(archive) as z:
        for member in z.infolist():
            if member.is_dir():
                continue
            name = member.filename
            if not name.startswith(prefix):
                raise ValueError(f"Unexpected file in {archive}: {name}")
            path = name[len(prefix):]
            if path in entries:
                raise ValueError(f"Duplicate file in {archive}: {name}")
            mode = member.external_attr >> 16
            kind = stat.S_IFMT(mode)
            if kind not in (0, stat.S_IFREG, stat.S_IFLNK) or (kind == stat.S_IFLNK and not links):
                raise ValueError(f"Unexpected file type in {archive}: {name}")
            with z.open(member) as data:
                digest = hashlib.sha256()
                for chunk in iter(lambda: data.read(1024 * 1024), b""):
                    digest.update(chunk)
                sha256 = digest.hexdigest()
            entries[path] = {
                "sha256": sha256,
                "bytes": member.file_size,
                "mode": 0o755 if mode & 0o111 else 0o644,
                "symlink": kind == stat.S_IFLNK,
            }
    if not entries:
        raise ValueError(f"No files in {archive}")
    return entries


def previous_files(path, root, links):
    if path.is_file():
        try:
            return inventory(path, root, links)
        except (ValueError, OSError, zipfile.BadZipFile) as error:
            print(f"Previous release ZIP ignored: {error}", file=sys.stderr)
    return {}


def add_package(full, previous, platform, root, output):
    mac = platform == "macos-arm64"
    files = inventory(full, root, mac)
    package = {"full": full.name, "files": files}
    if previous:
        old = previous_files(previous / full.name, root, mac)
        if old:
            known = {(entry["sha256"], entry["symlink"]) for entry in old.values()}
            changed = [path for path, entry in files.items()
                       if (entry["sha256"], entry["symlink"]) not in known]
            delta = output / f"Namelia-delta-{platform}.zip"
            with zipfile.ZipFile(full) as source, zipfile.ZipFile(delta, "w", zipfile.ZIP_DEFLATED) as dest:
                for path in sorted(changed):
                    name = f"{root}/{path}"
                    with source.open(name) as data, dest.open(name, "w", force_zip64=True) as out:
                        while chunk := data.read(1024 * 1024):
                            out.write(chunk)
            if delta.stat().st_size < full.stat().st_size:
                package["delta"] = delta.name
            else:
                delta.unlink()
    return package


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag")
    parser.add_argument("--macos", type=Path)
    parser.add_argument("--windows", type=Path)
    parser.add_argument("--previous", type=Path, help="Directory with previous stable release ZIPs")
    parser.add_argument("--output", type=Path, default=Path("dist"))
    parser.add_argument("--mark-windows", type=Path)
    args = parser.parse_args()
    if args.mark_windows:
        mark_windows(args.mark_windows)
        return
    if not args.tag or not re.fullmatch(r"v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", args.tag):
        parser.error("expected a stable --tag such as v1.0.0")
    if not args.macos and not args.windows:
        parser.error("provide --macos and/or --windows")
    args.output.mkdir(parents=True, exist_ok=True)
    packages = {}
    for platform, full in (("macos-arm64", args.macos), ("windows-x64", args.windows)):
        if not full:
            continue
        name, root = PACKAGES[platform]
        if full.name != name:
            parser.error(f"expected {name}")
        if platform == "macos-arm64":
            with zipfile.ZipFile(full) as z:
                info = plistlib.loads(z.read(f"{root}/Contents/Info.plist"))
                if info["CFBundleShortVersionString"] != args.tag[1:]:
                    parser.error("macOS CFBundleShortVersionString differs from --tag")
        (args.output / f"Namelia-delta-{platform}.zip").unlink(missing_ok=True)
        packages[platform] = add_package(full, args.previous, platform, root, args.output)
    write_json(args.output / MANIFEST, {"schema": 1, "tag": args.tag, "packages": packages})


if __name__ == "__main__":
    main()
