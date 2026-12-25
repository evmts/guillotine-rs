#!/usr/bin/env python3
"""Render the three videos, or write captions / sample frames.

  python3 render.py --captions                 rewrite captions/*.vtt
  python3 render.py --out DIR [state ...]      render MP4s (all three by default)
  python3 render.py --stills DIR [state ...]   one PNG per caption cue
"""
import argparse
import json
import pathlib
import shutil

import engineering
import product
import state

HERE = pathlib.Path(__file__).resolve().parent
MODULES = {"state": state, "product": product, "engineering": engineering}


def load(name):
    return MODULES[name].build(json.loads((HERE / "evidence.json").read_text()))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("videos", nargs="*")
    ap.add_argument("--out", type=pathlib.Path)
    ap.add_argument("--stills", type=pathlib.Path)
    ap.add_argument("--captions", action="store_true")
    args = ap.parse_args()
    if not (args.out or args.stills or args.captions):
        ap.error("choose --out, --stills or --captions")
    for name in args.videos or MODULES:
        v = load(name)
        if args.captions:
            (HERE / "captions").mkdir(exist_ok=True)
            (HERE / "captions" / f"{name}.vtt").write_text(v.vtt())
        if args.stills:
            args.stills.mkdir(parents=True, exist_ok=True)
            for i, (_, end, _) in enumerate(v.cues, 1):
                v.frame(round(end * 24) - 2).im.save(args.stills / f"{name}-{i:02}.png")
        if args.out:
            args.out.mkdir(parents=True, exist_ok=True)
            v.render(args.out / f"{name}.mp4")
            shutil.copyfile(HERE / "captions" / f"{name}.vtt", args.out / f"{name}.vtt")
        print(f"{name}: {v.duration:.2f} s, {len(v.cues)} cues, {v.frames} frames")


if __name__ == "__main__":
    main()
