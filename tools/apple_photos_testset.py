#!/usr/bin/env python3
"""Build and verify the disposable photo set for the Apple Photos test library (APPLE_PHOTOS_SPEC.md, 3.4).

    python3 tools/apple_photos_testset.py [--out DIR] [--cli lightcraft-cli]

macOS only (uses `sips`). It only writes plain files into DIR (default: corpus/apple-photos, gitignored) and never
touches Apple Photos. LightCraft needs HEIC support: cargo build --release -p lightcraft-cli --features heif. Sources are the CC0 files pinned with SHA-256 in apple_photos_testset.json; the rest is derived
from them. Files already present with the right hash are not downloaded again. The last step decodes every file with
LightCraft and macOS, and writes manifest.json with the origin of each file.
"""

import argparse
import concurrent.futures as cf
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RAW = {".rw2", ".dng"}


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def run(*cmd, timeout=180):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, timeout=timeout)
    if r.returncode != 0:
        raise RuntimeError(f"{Path(str(cmd[0])).name} failed: {(r.stderr or r.stdout).strip()[-400:]}")
    return r.stdout


def fetch(item, photos):
    dest = photos / item["name"]
    if not (dest.exists() and sha256(dest) == item["sha256"]):
        part = dest.with_name(dest.name + ".part")
        run("curl", "-sSfL", "--retry", "2", "--connect-timeout", "10", "-m", "600", "-o", part, item["url"], timeout=1900)
        if sha256(part) != item["sha256"]:
            part.unlink()
            raise RuntimeError("SHA-256 differs from the pinned value")
        part.replace(dest)
    return {"file": item["name"], "license": item["license"], "source": item["source"], "role": "original", "expect_preview_only": item.get("preview_only", False)}


def pixels(path):
    out = run("sips", "-g", "pixelWidth", "-g", "pixelHeight", path)
    nums = [int(line.split(":")[1]) for line in out.splitlines() if "pixel" in line]
    if len(nums) != 2 or min(nums) <= 0:
        raise RuntimeError("macOS reads no image size")
    return nums


def jpeg(src, dest):
    run("sips", "-s", "format", "jpeg", "-s", "formatOptions", "90", src, "--out", dest)


def blur(src, dest):
    """A defocused look: shrink to 1/16 and enlarge again."""
    w, h = pixels(src)
    with tempfile.TemporaryDirectory() as tmp:
        small = Path(tmp) / "small.jpg"
        run("sips", "-s", "format", "jpeg", "-z", max(1, h // 16), max(1, w // 16), src, "--out", small)
        run("sips", "-z", h, w, small, "--out", dest)


def derive(photos, cli):
    """Returns (file, from, role, action) for each derived file."""
    render = lambda s, d: run(cli, "render", s, "-o", d, "--quality", "90")  # noqa: E731
    jobs = [
        # Same stem as the raw, so Photos can pair them on import.
        ("DC-S1RM2_3x2_eshutter.JPG", "DC-S1RM2_3x2_eshutter.RW2", "raw+jpeg pair", render),
        ("DC-S5_ISO_640_6fmt_6000x4000.JPG", "DC-S5_ISO_640_6fmt_6000x4000.RW2", "raw+jpeg pair", render),
        ("mountains.jpg", "mountains-1920x1080.heic", "jpeg", jpeg),
        ("alpine.jpg", "alpine-4032x3024.heic", "jpeg", jpeg),
        ("forest.jpg", "forest-3024x4032.heic", "jpeg", jpeg),
        ("mist.jpg", "mist-1280x720.heic", "jpeg", jpeg),
        ("date-gps.jpg", "date-gps.heic", "jpeg with date and GPS", jpeg),
        ("alpine-blurred.jpg", "alpine-4032x3024.heic", "blurred", blur),
        ("forest-blurred.jpg", "forest-3024x4032.heic", "blurred", blur),
    ]
    copies = [
        ("mountains-duplicate.heic", "mountains-1920x1080.heic"),
        ("DC-S9_ISO100-duplicate.RW2", "DC-S9_ISO100.RW2"),
    ]
    for dest, src, role, make in jobs:
        make(photos / src, photos / dest)
        yield dest, src, role
    for dest, src in copies:
        shutil.copyfile(photos / src, photos / dest)
        yield dest, src, "exact duplicate"


def check(entry, photos, cli):
    """Decode with macOS and with LightCraft; raw files are rendered from the sensor data."""
    path = photos / entry["file"]
    entry["bytes"], entry["sha256"] = path.stat().st_size, sha256(path)
    entry["macos_pixels"] = pixels(path)
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "render.jpg"
        run(cli, "render", path, "-o", out)
        entry["lightcraft_pixels"] = pixels(out)
    if path.suffix.lower() in RAW:
        # An in-memory library: says why when only the embedded JPEG of a raw file could be used.
        line = run(cli, "run", "--import", path, "photo.inspect", "id=1").strip().splitlines()[-1]
        photo = json.loads(line)["result"]
        if photo["kind"] != "raw":
            raise RuntimeError(f"not taken as a raw file: {photo['kind']}")
        reason = photo.get("preview_only")  # left out of the JSON when the sensor data decodes
        if bool(reason) != entry.pop("expect_preview_only", False):
            raise RuntimeError(f"sensor data not decoded: {reason}" if reason else "decodes now: drop preview_only from the pinned list")
        entry["raw_decoded"] = not reason
    return entry


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--out", type=Path, default=ROOT / "corpus/apple-photos")
    p.add_argument("--cli", type=Path, default=ROOT / "target/release/lightcraft-cli")
    p.add_argument("--fetch-only", action="store_true", help="download and check hashes, then stop")
    a = p.parse_args()
    if sys.platform != "darwin":
        p.error("macOS only")
    photos = a.out / "photos"
    photos.mkdir(parents=True, exist_ok=True)
    items = json.loads(Path(__file__).with_suffix(".json").read_text())
    failed, entries = [], []

    with cf.ThreadPoolExecutor(4) as pool:
        for item, job in [(i, pool.submit(fetch, i, photos)) for i in items]:
            try:
                entries.append(job.result())
            except Exception as e:  # report every failing file, not only the first
                failed.append(f"{item['name']}: {e}")
    print(f"sources: {len(entries)} of {len(items)} present with the pinned SHA-256")
    if failed or a.fetch_only:
        print("\n".join(failed))
        return 1 if failed else 0

    origin = {e["file"]: e for e in entries}
    for name, src, role in derive(photos, a.cli):
        entries.append({"file": name, "license": origin[src]["license"], "source": origin[src]["source"], "derived_from": src, "role": role})

    # Two at a time: a high-resolution raw needs several GB while it renders.
    with cf.ThreadPoolExecutor(2) as pool:
        for e, job in [(e, pool.submit(check, e, photos, a.cli)) for e in entries]:
            try:
                job.result()
                note = {True: ", raw decoded", False: ", PREVIEW ONLY (expected)"}.get(e.get("raw_decoded"), "")
                print(f"ok   {e['file']}: macOS {e['macos_pixels']}, LightCraft {e['lightcraft_pixels']}{note}")
            except Exception as err:
                failed.append(f"FAIL {e['file']}: {err}")
    extra = {f.name for f in photos.iterdir() if f.name != ".DS_Store"} - {e["file"] for e in entries}
    if extra:
        failed.append(f"FAIL files not in the manifest: {sorted(extra)}")
    (a.out / "manifest.json").write_text(json.dumps(entries, indent=2) + "\n")
    print("\n".join(failed) or f"all {len(entries)} files verified")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
