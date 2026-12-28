"""Small Pillow drawing kit: fonts, colours, layout guards and the ffmpeg pipe."""
import functools
import pathlib
import re
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFont

W, H, FPS = 1280, 720, 24
MX = 72  # side margin
BODY = (112, 588)  # vertical band scenes may draw in
BG, PANEL, LINE = "#11151C", "#1A2029", "#38424F"
TEXT, DIM = "#EEF1F5", "#9CA8B6"
# One colour per side of the system, used the same way in all three videos.
RUST, ZIG, DB, WARN = "#F08A5D", "#46C2A8", "#8EA4FF", "#F2C14E"

FONT_FILES = {
    "sans": ("Inter-Regular.otf", "DejaVuSans.ttf", "Arial.ttf"),
    "bold": ("Inter-SemiBold.otf", "DejaVuSans-Bold.ttf", "Arial Bold.ttf"),
    "head": ("InterDisplay-Bold.otf", "DejaVuSans-Bold.ttf", "Arial Bold.ttf"),
    "mono": ("JetBrainsMono-Regular.ttf", "DejaVuSansMono.ttf", "Courier New.ttf"),
    "monob": ("JetBrainsMono-Bold.ttf", "DejaVuSansMono-Bold.ttf", "Courier New Bold.ttf"),
}


class LayoutError(Exception):
    pass


@functools.lru_cache(None)
def locate_font(name):
    for folder in ("/usr/share/fonts", "~/Library/Fonts", "/Library/Fonts", "/System/Library/Fonts"):
        path = next(pathlib.Path(folder).expanduser().rglob(name), None)
        if path is not None:
            return path
    return None


@functools.lru_cache(None)
def font(kind, size):
    for name in FONT_FILES[kind]:
        path = locate_font(name)
        if path:
            f = ImageFont.truetype(str(path), size)
            if name.startswith("JetBrains"):
                # keep code literal: no "->" ligatures
                f = ImageFont.truetype(str(path), size, layout_engine=ImageFont.Layout.BASIC)
            return f
    raise SystemExit(f"no font found for {kind}: install one of {FONT_FILES[kind]}")


@functools.lru_cache(None)
def rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


def mix(a, b, k):
    return tuple(round(x + (y - x) * k) for x, y in zip(rgb(a), rgb(b)))


def ease(k):
    k = min(1.0, max(0.0, k))
    return 1 - (1 - k) ** 3


class Canvas:
    """Draws with an opacity `a`, faked by mixing towards the known backdrop."""

    def __init__(self):
        self.im = Image.new("RGB", (W, H), BG)
        self.d = ImageDraw.Draw(self.im)
        self.boxes = []  # (x0, y0, x1, y1, text) of visible text, for the overlap check

    def text(self, x, y, s, size=24, color=TEXT, kind="sans", a=1.0, on=BG, anchor="la", maxw=None, band=BODY):
        if a <= 0.02 or not s:
            return x
        f = font(kind, size)
        box = self.d.textbbox((x, y), s, font=f, anchor=anchor)
        right = W - MX if maxw is None else x + maxw
        if box[0] < MX - 2 or box[2] > right + 1 or box[1] < band[0] - 1 or box[3] > band[1] + 1:
            raise LayoutError(f"text outside its area {box}: {s!r}")
        self.boxes.append((*box, s))
        self.d.text((x, y), s, font=f, fill=mix(on, color, a), anchor=anchor)
        return box[2]

    def panel(self, x0, y0, x1, y1, fill=PANEL, edge=None, a=1.0, r=10, w=2):
        if a <= 0.02:
            return
        self.d.rounded_rectangle((x0, y0, x1, y1), r, fill=mix(BG, fill, a),
                                 outline=mix(BG, edge, a) if edge else None, width=w)

    def rect(self, x0, y0, x1, y1, color, a=1.0, on=BG):
        if a > 0.02 and x1 > x0 and y1 > y0:
            self.d.rectangle((x0, y0, x1, y1), fill=mix(on, color, a))

    def line(self, pts, color=LINE, w=2, a=1.0, on=BG):
        if a > 0.02:
            self.d.line(pts, fill=mix(on, color, a), width=w)

    def dot(self, x, y, r, color, a=1.0, on=BG, hollow=False):
        if a > 0.02:
            c = mix(on, color, a)
            self.d.ellipse((x - r, y - r, x + r, y + r), fill=rgb(on) if hollow else c, outline=c, width=3)

    def arrow(self, x0, y0, x1, y1, color, k=1.0, w=3):
        """Axis-aligned arrow drawn to fraction k of its length."""
        if k <= 0.02:
            return
        x, y = x0 + (x1 - x0) * k, y0 + (y1 - y0) * k
        self.d.line((x0, y0, x, y), fill=rgb(color), width=w)
        sx, sy = (x1 > x0) - (x1 < x0), (y1 > y0) - (y1 < y0)
        self.d.polygon([(x + sx * 4, y + sy * 4), (x - sx * 9 - sy * 7, y - sy * 9 - sx * 7),
                        (x - sx * 9 + sy * 7, y - sy * 9 + sx * 7)], fill=rgb(color))

    def code(self, x, y, lines, a=1.0, size=20, step=30, hot=(), color=TEXT, on=PANEL, first=None, maxw=None):
        """Code block. `first` adds true source line numbers; `hot` rows stay bright."""
        for i, s in enumerate(lines):
            c = color if not hot or i in hot else DIM
            cx = x
            if first is not None:
                self.text(x, y + i * step, f"{first + i:>4}", size, "#66727F" if i not in hot else DIM, "mono", a, on)
                cx = x + round(font("mono", size).getlength("0" * 6))
            body = s.lstrip(" ")
            cx += round(font("mono", size).getlength("0" * (len(s) - len(body))))
            self.text(cx, y + i * step, body, size, c, "monob" if i in hot else "mono", a, on, maxw=maxw)


def wrap(s, f, width):
    rows, row = [], ""
    for word in s.split():
        trial = f"{row} {word}".strip()
        if f.getlength(trial) > width:
            rows.append(row)
            row = word
        else:
            row = trial
    return rows + [row]


CAP_FONT = ("sans", 27)


def draw_caption(cv, s):
    f = font(*CAP_FONT)
    rows = wrap(s, f, W - 2 * MX - 60)
    if len(rows) > 2:
        raise LayoutError(f"caption needs {len(rows)} rows: {s!r}")
    cv.d.rectangle((0, 624, W, H), fill="#090C11")
    y = 672 - 18 * (len(rows) - 1)
    for i, r in enumerate(rows):
        cv.d.text((W // 2, y + 36 * i), r, font=f, fill=TEXT, anchor="mm")


class Scene:
    """title, source footnote, draw(cv, k) and caption cues that also time the visuals.

    k(i) is the eased progress of cue i's entrance; k(i, delay, dur) staggers it.
    """

    def __init__(self, title, source, draw, cues):
        self.title, self.source, self.draw = title, source, draw
        self.cues = [c if isinstance(c, tuple) else (c, None) for c in cues]

    def durations(self):
        # 15.5 characters a second plus a beat, never under 2.8 s, on whole frames
        return [round((d or max(2.8, len(s) / 15.5 + 0.5)) * FPS) / FPS for s, d in self.cues]


class Video:
    def __init__(self, name, scenes):
        self.name, self.scenes = name, scenes
        self.timeline, self.cues, t = [], [], 0.0
        for sc in scenes:
            starts = []
            for (s, _), d in zip(sc.cues, sc.durations()):
                starts.append(t)
                self.cues.append((t, t + d, s))
                t += d
            self.timeline.append((starts[0], t, starts, sc))
        self.duration = t
        self.frames = round(t * FPS)

    def frame(self, n):
        t = n / FPS
        start, end, starts, sc = next(x for x in self.timeline if t < x[1] - 1e-6)
        cv = Canvas()

        def k(i, delay=0.0, dur=0.6):
            return ease((t - starts[i] - delay) / dur)

        cv.text(MX, 42, sc.title, 38, TEXT, "head", ease((t - start) / 0.4), band=(20, 104))
        sc.draw(cv, k)
        cv.text(MX, 596, sc.source, 16, DIM, "sans", band=(590, 622))
        draw_caption(cv, next(s for a, b, s in self.cues if a - 1e-6 <= t < b - 1e-6))
        return cv

    def vtt(self):
        def ts(x):
            ms = round(x * 1000)
            return f"{ms // 3600000:02}:{ms // 60000 % 60:02}:{ms // 1000 % 60:02}.{ms % 1000:03}"
        body = "\n\n".join(f"{i}\n{ts(a)} --> {ts(b)}\n{s}" for i, (a, b, s) in enumerate(self.cues, 1))
        return f"WEBVTT\n\n{body}\n"

    def render(self, out):
        cmd = ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}",
               "-r", str(FPS), "-i", "-", "-an", "-c:v", "libx264", "-preset", "medium", "-crf", "18",
               "-pix_fmt", "yuv420p", "-threads", "1", "-x264-params", "threads=1", "-movflags", "+faststart",
               str(out)]
        p = subprocess.Popen(cmd, stdin=subprocess.PIPE)
        for n in range(self.frames):
            p.stdin.write(self.frame(n).im.tobytes())
        p.stdin.close()
        if p.wait():
            sys.exit(f"ffmpeg failed for {out}")


def parse_vtt(s):
    def sec(x):
        h, m, r = x.split(":")
        return int(h) * 3600 + int(m) * 60 + float(r)
    return [(sec(a), sec(b), c) for a, b, c in re.findall(r"(\S+) --> (\S+)\n(.+)", s)]
