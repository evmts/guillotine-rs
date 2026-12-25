#!/usr/bin/env python3
"""Checks for scenes, captions, quoted source and rendered files.

  python3 checks.py                       layout, captions, evidence arithmetic
  python3 checks.py --repo CHECKOUT       also compare quoted code with the source tree
  python3 checks.py --videos DIR          also probe the rendered MP4s
"""
import argparse
import io
import json
import pathlib
import subprocess

from PIL import Image, ImageChops, ImageStat

import engineering
import kit
import product
from render import HERE, MODULES, load


def scenes(name):
    v = load(name)
    assert 45 <= v.duration <= 90, f"{name} lasts {v.duration:.1f} s"
    frames = {round(v.duration * kit.FPS) - 1}
    for a, b, _ in v.cues:  # early, middle and settled state of every cue
        frames |= {round(a * kit.FPS) + 8, round((a + b) / 2 * kit.FPS), round(b * kit.FPS) - 1}
    for n in sorted(frames):
        boxes = v.frame(n).boxes  # raises LayoutError when text leaves its area
        for i, p in enumerate(boxes):
            for q in boxes[i + 1:]:
                if min(p[2], q[2]) - max(p[0], q[0]) > 1 and min(p[3], q[3]) - max(p[1], q[1]) > 1:
                    raise AssertionError(f"{name} frame {n}: {p[4]!r} overlaps {q[4]!r}")
    return v, len(frames)


def captions(v):
    cues = kit.parse_vtt((HERE / "captions" / f"{v.name}.vtt").read_text())
    assert [c for *_, c in cues] == [c for *_, c in v.cues], "sidecar is stale: run render.py --captions"
    assert cues[0][0] == 0 and abs(cues[-1][1] - v.duration) < 0.002
    for (a, b, s), nxt in zip(cues, cues[1:] + [None]):
        assert len(s) / (b - a) <= 17, f"too fast to read: {s!r}"
        assert nxt is None or abs(nxt[0] - b) < 0.002, f"gap after {s!r}"
    for c, w in zip(cues, v.cues):
        assert abs(c[0] - w[0]) < 0.002 and abs(c[1] - w[1]) < 0.002


def quotes(repo):
    def same(path, first, lines):
        src = (repo / path).read_text().splitlines()[first - 1:first - 1 + len(lines)]
        cut = min(len(s) - len(s.lstrip()) for s in src if s.strip())
        assert [s[cut:] for s in src] == lines, f"{path}:{first} differs from the excerpt"
    same("vendor/guillotine-mini/storage.zig", 60, engineering.LOAD_ZIG)
    same("src/guillotine_mini/database_bridge.rs", 266, engineering.LOAD_RS)
    example = "".join((HERE / "example/counter_call.rs").read_text().split())
    for part in " ".join(product.SETUP).split(";"):  # the slide compacts whitespace
        assert "".join(part.split()) in example, f"example lacks {part!r}"
    doc = " ".join((repo / "docs/foundry-and-reth.md").read_text().split())
    for s in ("Stock `forge` does not load this crate as a runtime EVM plugin.",
              "This is experimental, not a production consensus execution integration."):
        assert s in doc


def video(v, folder):
    path = folder / f"{v.name}.mp4"
    info = json.loads(subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_streams", "-show_format", "-count_frames", "-of", "json", str(path)]))
    assert [s["codec_type"] for s in info["streams"]] == ["video"], "expected one video stream and no audio"
    s = info["streams"][0]
    assert (s["width"], s["height"], s["r_frame_rate"], s["pix_fmt"]) == (1280, 720, "24/1", "yuv420p")
    assert int(s["nb_read_frames"]) == v.frames
    assert abs(float(info["format"]["duration"]) - v.duration) < 0.05
    for a, b, c in v.cues:  # decoded picture matches the scene, so its caption is burned in on time
        n = round((a + b) / 2 * kit.FPS)
        png = subprocess.check_output(["ffmpeg", "-loglevel", "error", "-ss", f"{(n + 0.5) / kit.FPS - 1 / kit.FPS:.4f}",
                                       "-i", str(path), "-frames:v", "1", "-threads", "1", "-f", "image2pipe", "-c:v", "png", "-"])
        got = Image.open(io.BytesIO(png)).convert("RGB")
        want = v.frame(n).im
        for box in ((0, 0, 1280, 624), (0, 624, 1280, 720)):
            diff = max(ImageStat.Stat(ImageChops.difference(got.crop(box), want.crop(box))).mean)
            assert diff < 3, f"{v.name} frame {n} differs by {diff:.1f} during {c!r}"
    return path.stat().st_size


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", type=pathlib.Path)
    ap.add_argument("--videos", type=pathlib.Path)
    args = ap.parse_args()
    if args.repo:
        quotes(args.repo)
        print("quoted code and documentation match the checkout")
    for name in MODULES:
        v, n = scenes(name)
        captions(v)
        print(f"{name}: {v.duration:.2f} s, {len(v.cues)} cues without gaps, {n} frames free of clipping and overlap")
        if args.videos:
            print(f"{name}.mp4: silent 1280x720 at 24 fps, {v.frames} frames, {video(v, args.videos)} bytes, picture matches")


if __name__ == "__main__":
    main()
