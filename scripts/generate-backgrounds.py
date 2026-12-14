#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Paint Browsella's bundled background artwork.

Original procedural scenes at 3840x2160 (16:9), saved losslessly enough for a
desktop wallpaper as high-quality WebP. No third-party imagery is used.

    python3 scripts/generate-backgrounds.py            # full 4K render
    python3 scripts/generate-backgrounds.py --preview  # fast 960x540 contact set
    python3 scripts/generate-backgrounds.py --only aurora sunset

Requires numpy and Pillow.
"""
from __future__ import annotations

import argparse
import math
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

W, H = 3840, 2160
OUT = Path(__file__).resolve().parent.parent / "ui" / "public" / "media" / "backgrounds"


# --------------------------------------------------------------------------
# Coordinates and noise
# --------------------------------------------------------------------------

def grid() -> tuple[np.ndarray, np.ndarray]:
    y, x = np.mgrid[0:H, 0:W].astype(np.float32)
    return x / (W - 1), y / (H - 1)


def smoothstep(edge0: float, edge1: float, value: np.ndarray) -> np.ndarray:
    span = edge1 - edge0
    safe = np.where(np.abs(span) > 1e-9, span, 1e-9)
    t = np.clip((value - edge0) / safe, 0.0, 1.0)
    return t * t * (3 - 2 * t)


def value_noise(w: int, h: int, res: int, seed: int) -> np.ndarray:
    rng = np.random.default_rng(seed)
    lattice = rng.random((res + 1, res + 1)).astype(np.float32)
    xs = np.linspace(0, res, w, dtype=np.float32)
    ys = np.linspace(0, res, h, dtype=np.float32)
    x0 = np.floor(xs).astype(np.int32)
    y0 = np.floor(ys).astype(np.int32)
    x1 = np.minimum(x0 + 1, res)
    y1 = np.minimum(y0 + 1, res)
    tx = (xs - x0)[None, :]
    ty = (ys - y0)[:, None]
    tx = tx * tx * (3 - 2 * tx)
    ty = ty * ty * (3 - 2 * ty)
    top = lattice[y0][:, x0] * (1 - tx) + lattice[y0][:, x1] * tx
    bottom = lattice[y1][:, x0] * (1 - tx) + lattice[y1][:, x1] * tx
    return top * (1 - ty) + bottom * ty


def fbm(w: int, h: int, seed: int, base: int = 3, octaves: int = 6,
        gain: float = 0.5, lacunarity: float = 2.0) -> np.ndarray:
    out = np.zeros((h, w), np.float32)
    amp, total, res = 1.0, 0.0, float(base)
    for octave in range(octaves):
        out += amp * value_noise(w, h, int(res), seed + octave * 131)
        total += amp
        amp *= gain
        res *= lacunarity
    return out / total


# --------------------------------------------------------------------------
# Colour and compositing
# --------------------------------------------------------------------------

def palette(stops: list[tuple[float, tuple[int, int, int]]], t: np.ndarray) -> np.ndarray:
    t = np.clip(t, 0.0, 1.0)
    out = np.zeros(t.shape + (3,), np.float32)
    for (p0, c0), (p1, c1) in zip(stops, stops[1:]):
        span = max(p1 - p0, 1e-6)
        local = np.clip((t - p0) / span, 0.0, 1.0)
        weight = ((t >= p0) & (t <= p1)).astype(np.float32)
        a = np.array(c0, np.float32) / 255.0
        b = np.array(c1, np.float32) / 255.0
        out += (a + (b - a) * local[..., None]) * weight[..., None]
    return out


def vertical(stops: list[tuple[float, tuple[int, int, int]]]) -> np.ndarray:
    t = np.linspace(0, 1, H, dtype=np.float32)[:, None].repeat(W, axis=1)
    return palette(stops, t)


def over(base: np.ndarray, colour: tuple[int, int, int] | np.ndarray, alpha: np.ndarray) -> np.ndarray:
    c = np.asarray(colour, np.float32)
    if c.ndim == 1:
        c = c / 255.0
    a = np.clip(alpha, 0, 1)[..., None]
    return base * (1 - a) + c[None, None, :] * a


def screen(base: np.ndarray, colour: tuple[int, int, int] | np.ndarray, alpha: np.ndarray) -> np.ndarray:
    c = np.asarray(colour, np.float32)
    if c.ndim == 1:
        c = c / 255.0
    a = np.clip(alpha, 0, 1)[..., None]
    return 1.0 - (1.0 - base) * (1.0 - c[None, None, :] * a)


def radial(x: np.ndarray, y: np.ndarray, cx: float, cy: float, radius: float,
           aspect: float = 1.0) -> np.ndarray:
    d = np.sqrt(((x - cx) / aspect) ** 2 + (y - cy) ** 2)
    return np.exp(-(d / radius) ** 2)


# --------------------------------------------------------------------------
# Scene parts
# --------------------------------------------------------------------------

def stars(x: np.ndarray, y: np.ndarray, seed: int, count: int, brightness: float = 1.0) -> np.ndarray:
    """Local splats: full-resolution gaussians per star were the slow path."""
    rng = np.random.default_rng(seed)
    canvas = np.zeros((H, W), np.float32)
    for _ in range(count):
        sx = int(rng.integers(0, W))
        sy = int(rng.integers(0, max(1, int(H * 0.62))))
        radius = max(1.0, (1.1 + rng.random() * 2.6) * (W / 3840))
        reach = int(math.ceil(radius * 3))
        y0, y1 = max(0, sy - reach), min(H, sy + reach + 1)
        x0, x1 = max(0, sx - reach), min(W, sx + reach + 1)
        gy, gx = np.mgrid[y0:y1, x0:x1].astype(np.float32)
        power = (rng.random() ** 7) * brightness
        canvas[y0:y1, x0:x1] += power * np.exp(
            -((gx - sx) ** 2 + (gy - sy) ** 2) / (2 * radius * radius))
    return canvas


def ridge_profile(seed: int, base: float, amp: float, roughness: int) -> np.ndarray:
    n = fbm(W, 1, seed, base=3, octaves=6)[0] - 0.5
    xs = np.linspace(0, 1, W, dtype=np.float32)
    profile = base + n * amp
    for i in range(roughness):
        profile += (np.sin(xs * math.pi * (2 + i * 1.7) + seed * 0.7 + i) *
                    amp * (0.22 / (i + 1)))
    return profile


def mountain(img: np.ndarray, seed: int, base: float, amp: float,
             colour: tuple[int, int, int], haze: float,
             haze_colour: tuple[int, int, int] = (170, 190, 210),
             texture: float = 0.4, roughness: int = 3,
             snow: float = 0.0) -> np.ndarray:
    profile = ridge_profile(seed, base, amp, roughness)
    y = np.linspace(0, 1, H, dtype=np.float32)[:, None]
    feather = 3.0 * (W / 3840)
    mask = smoothstep(profile[None, :] - feather, profile[None, :] + feather, y)
    detail = fbm(W, H, seed + 17, base=8, octaves=5)
    shade = 0.62 + (detail - 0.5) * texture
    c = np.array(colour, np.float32) / 255.0
    face = c[None, None, :] * shade[..., None]
    img = img * (1 - mask[..., None]) + face * mask[..., None]
    if snow > 0:
        # Snow gathers on the upper slopes, fading down from the ridge line.
        height = y - profile[None, :]
        cap = np.exp(-(np.clip(height, 0, None) / 0.035) ** 2) * mask * snow
        img = over(img, (232, 240, 248), cap * 0.85)
    # Atmospheric haze hugging the ridge line.
    band = np.exp(-((y - profile[None, :]) / (amp * 0.32 + 1e-6)) ** 2) * mask
    hc = np.array(haze_colour, np.float32) / 255.0
    img = img * (1 - band[..., None] * haze) + hc[None, None, :] * band[..., None] * haze
    return img


def water(img: np.ndarray, horizon: int, tint: tuple[int, int, int],
          strength: float = 0.55, ripple: float = 1.0, seed: int = 5) -> np.ndarray:
    sky = img[:horizon][::-1]
    reflected = np.zeros_like(img[horizon:])
    take = min(sky.shape[0], reflected.shape[0])
    reflected[:take] = sky[:take]
    small = Image.fromarray((np.clip(reflected, 0, 1) * 255).astype(np.uint8))
    small = small.resize((max(1, W // 4), max(1, reflected.shape[0] // 4)), Image.BILINEAR)
    small = small.filter(ImageFilter.GaussianBlur(radius=1.4))
    reflected = np.asarray(small.resize((W, reflected.shape[0]), Image.BILINEAR),
                           dtype=np.float32) / 255.0
    xs = np.linspace(0, 1, W, dtype=np.float32)[None, :]
    ys = np.linspace(0, 1, reflected.shape[0], dtype=np.float32)[:, None]
    wave = np.sin(xs * 44 + ys * 9 + fbm(W, reflected.shape[0], seed, base=24, octaves=3) * 6)
    reflected *= (0.82 + wave * 0.18 * ripple)[..., None]
    tc = np.array(tint, np.float32) / 255.0
    reflected = reflected * 0.7 + tc[None, None, :] * 0.3
    fade = np.linspace(1.0, 0.65, reflected.shape[0], dtype=np.float32)[:, None, None]
    img = img.copy()
    region = img[horizon:] * (1 - strength) + reflected * fade * strength
    img[horizon:] = region
    return img


def pine_tree(img: np.ndarray, cx: float, base: float, height: float, width: float,
              colour: tuple[int, int, int], softness: float = 2.0) -> np.ndarray:
    x, y = grid()
    px = softness / W
    mask = np.zeros((H, W), np.float32)
    tiers = 5
    for tier in range(tiers):
        t0 = tier / tiers
        cy = base - height * (0.12 + t0 * 0.76)
        top = cy - height * 0.34
        half = width * (1.0 - t0 * 0.82)
        frac = (y - top) / max(1e-6, cy - top)
        edge = np.abs(x - cx) - half * frac
        inside = ((y >= top) & (y <= cy)).astype(np.float32)
        mask = np.maximum(mask, inside * smoothstep(px, -px, edge))
    trunk = box(x, y, cx, base - height * 0.08, width * 0.12, height * 0.22, softness)
    mask = np.maximum(mask, trunk)
    return over(img, colour, mask * 0.95)


def box(x: np.ndarray, y: np.ndarray, cx: float, cy: float, w: float, h: float,
        soft: float = 1.5) -> np.ndarray:
    px = soft / W
    py = soft / H
    return (smoothstep(cx - w / 2 - px, cx - w / 2 + px, x) *
            smoothstep(cx + w / 2 + px, cx + w / 2 - px, x) *
            smoothstep(cy - h / 2 - py, cy - h / 2 + py, y) *
            smoothstep(cy + h / 2 + py, cy + h / 2 - py, y))


def bloom(img: np.ndarray, threshold: float = 0.58, amount: float = 0.22) -> np.ndarray:
    bright = np.clip(img - threshold, 0, None)
    small = Image.fromarray((np.clip(bright, 0, 1) * 255).astype(np.uint8))
    sw, sh = max(1, W // 4), max(1, H // 4)
    small = small.resize((sw, sh), Image.BILINEAR).filter(ImageFilter.GaussianBlur(radius=6))
    blown = np.asarray(small.resize((W, H), Image.BILINEAR), dtype=np.float32) / 255.0
    return img + blown * amount


def vignette(img: np.ndarray, strength: float = 0.4) -> np.ndarray:
    x, y = grid()
    x = x * 2 - 1
    y = y * 2 - 1
    d = np.sqrt((x * 0.82) ** 2 + (y * 0.92) ** 2) / 1.18
    return img * np.clip(1 - d ** 2 * strength, 0, 1)[..., None]


def finish(img: np.ndarray, name: str, exposure: float = 1.0, contrast: float = 1.06) -> None:
    img = np.clip(img * exposure, 0, 1)
    img = np.clip((img - 0.5) * contrast + 0.5, 0, 1)
    img = bloom(img)
    img = vignette(img)
    rng = np.random.default_rng(abs(hash(name)) & 0xFFFF)
    grain = rng.normal(0, 0.006, (H, W, 1)).astype(np.float32)
    dither = (rng.random((H, W, 1)).astype(np.float32) - 0.5) * (1.2 / 255)
    out = np.clip(img + grain + dither, 0, 1)
    OUT.mkdir(parents=True, exist_ok=True)
    image = Image.fromarray((out * 255 + 0.5).astype(np.uint8))
    image.save(OUT / f"{name}.webp", quality=92, method=6)
    image.thumbnail((480, 480))  # Settings gallery
    image.save(OUT / f"{name}-thumb.webp", quality=82, method=6)
    print(f"  {name}.webp")


# --------------------------------------------------------------------------
# Scenes
# --------------------------------------------------------------------------

def scene_aurora() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (3, 6, 20)), (.38, (8, 16, 46)), (.6, (16, 30, 70)),
                    (.74, (30, 44, 88)), (1, (5, 8, 22))])
    img = screen(img, (40, 70, 140), radial(x, y, .6, -.7, .8) * .35)
    img = screen(img, (90, 50, 130), radial(x, y, -.5, -.8, .7) * .28)
    img = screen(img, (255, 255, 255), stars(x, y, 4, 520) * 1.1)
    rng = np.random.default_rng(11)
    curtains = [((70, 220, 170), -.14, .12, 1.4), ((90, 150, 240), -.02, .1, 1.9),
                ((170, 110, 230), .14, .13, 1.1), ((80, 230, 210), .3, .09, 2.6)]
    for i, (colour, centre, thick, freq) in enumerate(curtains):
        noise = fbm(W, H, 31 + i * 37, base=5, octaves=5) - .5
        wave = np.sin(x * freq * math.tau + noise * 3.2) * .13
        band = np.exp(-((y - centre - wave) / thick) ** 2)
        curtain = np.clip(fbm(W, H, 71 + i * 13, base=22, octaves=3) * 1.8 - .2, 0, 1)
        rays = np.clip(np.sin(x * (22 + i * 9) + noise * 7) * .5 + .5, 0, 1) ** 2
        fade = np.clip(1.05 - (y + .05) * .9, 0, 1)
        alpha = band * (.22 + curtain * .5 + rays * .34) * fade
        img = screen(img, colour, alpha * .8)
    img = water(img, int(H * .8), (18, 30, 60), strength=.5, ripple=.8, seed=9)
    img = mountain(img, 21, .58, .16, (10, 16, 34), .5, (70, 110, 160), .3, 4, snow=.25)
    img = mountain(img, 22, .68, .12, (6, 10, 22), .3, (60, 90, 140), .2, 3, snow=.1)
    return img


def scene_alpine() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (60, 106, 160)), (.32, (110, 156, 200)), (.55, (168, 202, 228)),
                    (.72, (206, 224, 238)), (1, (120, 150, 175))])
    img = screen(img, (255, 244, 214), radial(x, y, .72, -.15, .42) * .55)
    clouds = fbm(W, H, 33, base=4, octaves=5)
    img = over(img, (246, 250, 255), np.clip((clouds - .52) * 1.9, 0, 1) * .55)
    img = mountain(img, 41, .38, .2, (96, 124, 154), .55, (214, 230, 244), .35, 5, snow=.75)
    img = mountain(img, 42, .55, .16, (64, 90, 120), .35, (200, 220, 238), .3, 5, snow=.65)
    img = mountain(img, 43, .72, .12, (34, 52, 72), .2, (190, 212, 232), .25, 4, snow=.4)
    for i, (cx, h, w) in enumerate([(.08, .16, .05), (.16, .22, .06), (.9, .2, .06), (.96, .14, .05)]):
        img = pine_tree(img, cx, .88, h, w, (12, 24, 28), 2.0)
    fog = fbm(W, H, 51, base=6, octaves=4)
    img = over(img, (225, 236, 246), np.clip((fog - .5) * 1.4, 0, 1) * .25 * (y > .6))
    return img


def scene_ocean() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (46, 74, 104)), (.3, (78, 120, 150)), (.44, (150, 184, 202)),
                    (.46, (36, 78, 106)), (.72, (16, 46, 76)), (1, (4, 14, 30))])
    img = screen(img, (255, 236, 206), radial(x, y, .32, .42, .35) * .4)
    clouds = fbm(W, H, 61, base=4, octaves=5)
    img = over(img, (246, 240, 230), np.clip((clouds - .58) * 1.8, 0, 1) * .35 * (y < .45))
    horizon = int(H * .46)
    swell = fbm(W, H, 64, base=6, octaves=5)
    depth = np.clip((y - .46) / .54, 0, 1)
    lines = np.sin((y * 90 + swell * 14) * math.pi) * .5 + .5
    img = screen(img, (120, 180, 205), lines * depth * .18)
    img = screen(img, (255, 214, 160), radial(x, y, .32, .46, .28, aspect=1.6) * depth * .25)
    foam = np.clip(fbm(W, H, 66, base=18, octaves=3) - .62, 0, 1) * depth * 1.6
    img = screen(img, (235, 245, 250), foam * .5)
    return img


def scene_space() -> np.ndarray:
    x, y = grid()
    img = np.zeros((H, W, 3), np.float32) + np.array([.012, .014, .03], np.float32)
    # Milky Way band, rotated a little.
    band_dist = (x * .55 + y * .83) - .12
    band = np.exp(-(band_dist / .26) ** 2)
    clouds = fbm(W, H, 71, base=3, octaves=7)
    dust = fbm(W, H, 72, base=5, octaves=6)
    img = screen(img, (72, 76, 110), band * (.25 + clouds * .55))
    img = screen(img, (120, 96, 150), band * np.clip(dust - .52, 0, 1) * 1.2)
    img = over(img, (5, 6, 12), band * np.clip(.55 - dust, 0, 1) * 1.1)
    img = screen(img, (255, 255, 255), stars(x, y, 78, 1400, 1.2))
    # A quiet planet on the right with a lit rim.
    px, py, pr = .82, .38, .44
    d = np.sqrt((x - px) ** 2 + (y - py) ** 2)
    body = smoothstep(pr, pr - 0.002, d)
    shade = np.clip((px - x) / pr * .9 + .55, .03, 1)
    planet = np.stack([shade * .10, shade * .16, shade * .30], axis=-1)
    texture = fbm(W, H, 79, base=6, octaves=5)
    planet *= (.8 + texture[..., None] * .5)
    img = img * (1 - body[..., None]) + planet * body[..., None]
    rim = np.exp(-((d - pr) / .006) ** 2) * np.clip((px - x) / pr + .45, 0, 1)
    img = screen(img, (150, 190, 240), rim * .5)
    return img


def scene_nebula() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (6, 4, 18)), (.45, (20, 8, 38)), (1, (4, 3, 12))])
    n1 = fbm(W, H, 81, base=3, octaves=7)
    n2 = fbm(W, H, 82, base=4, octaves=6)
    n3 = fbm(W, H, 83, base=8, octaves=5)
    img = screen(img, (70, 20, 90), np.clip((n1 - .42) * 1.7, 0, 1) * radial(x, y, -.1, -.05, .85))
    img = screen(img, (22, 44, 120), np.clip((n2 - .5) * 1.9, 0, 1) * radial(x, y, .35, .2, .8))
    img = screen(img, (150, 80, 180), np.clip((n3 - .55) * 2.4, 0, 1) * .55)
    img = screen(img, (255, 255, 255), stars(x, y, 84, 900))
    img = screen(img, (200, 210, 255), radial(x, y, -.2, .1, .25) * .18)
    return img


def scene_japanese_night() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (8, 10, 28)), (.3, (18, 20, 48)), (.52, (46, 32, 60)),
                    (.66, (92, 52, 64)), (.72, (120, 74, 70)), (.78, (10, 14, 28)), (1, (4, 6, 14))])
    # Moon and haze.
    img = screen(img, (255, 240, 214), radial(x, y, .24, .2, .05) * .9)
    img = screen(img, (255, 226, 190), radial(x, y, .24, .2, .2) * .16)
    # Far skyline.
    rng = np.random.default_rng(101)
    cursor = -0.05
    while cursor < 1.05:
        width = .02 + rng.random() * .045
        height = .06 + rng.random() ** 2 * .16
        top = .7 - height
        m = box(x, y, cursor + width / 2, top + height / 2, width, height, 1.5)
        img = over(img, (14, 16, 30), m * .9)
        for _ in range(int(height * 90)):
            wx = cursor + .004 + rng.random() * max(width - .008, .002)
            wy = top + .008 + rng.random() * max(height - .016, .004)
            warm = (255, 196, 120) if rng.random() > .3 else (180, 220, 255)
            img = screen(img, warm, box(x, y, wx, wy, .003, .004, 1.0) * (.5 + rng.random() * .5))
        cursor += width + .004 + rng.random() * .008
    # Water and its warm reflection.
    img = water(img, int(H * .78), (20, 26, 44), strength=.6, ripple=1.3, seed=14)
    img = screen(img, (255, 180, 110), radial(x, y, .5, .88, .4, aspect=2.4) * .12)
    # Torii gate, the foreground read of the scene.
    dark = (6, 6, 10)
    img = over(img, dark, box(x, y, .36, .78, .018, .28, 2.0))
    img = over(img, dark, box(x, y, .64, .78, .018, .28, 2.0))
    img = over(img, dark, box(x, y, .5, .63, .38, .018, 2.0))
    img = over(img, dark, box(x, y, .5, .70, .31, .012, 2.0))
    # Slight curve at the lintel ends.
    img = over(img, dark, box(x, y, .30, .625, .06, .012, 2.0))
    img = over(img, dark, box(x, y, .70, .625, .06, .012, 2.0))
    # Lantern glows.
    img = screen(img, (255, 170, 90), radial(x, y, .28, .84, .03) * .5)
    img = screen(img, (255, 170, 90), radial(x, y, .72, .84, .03) * .5)
    return img


def scene_forest() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (8, 20, 18)), (.35, (14, 34, 30)), (.6, (26, 52, 44)),
                    (.82, (10, 22, 20)), (1, (3, 8, 8))])
    img = screen(img, (180, 210, 170), radial(x, y, .3, -.1, .45) * .25)
    for i, (cx, base, h, w, c) in enumerate([
        (.1, .72, .42, .18, (12, 30, 26)), (.9, .7, .46, .2, (12, 30, 26)),
        (.28, .8, .36, .16, (9, 24, 22)), (.72, .82, .4, .18, (9, 24, 22)),
        (.5, .9, .3, .14, (6, 18, 16))]):
        img = pine_tree(img, cx, base, h, w, c, 2.0)
    fog = fbm(W, H, 91, base=5, octaves=4)
    for band_y, strength in [(.58, .5), (.7, .38), (.84, .26)]:
        band = np.exp(-((y - band_y - (fog - .5) * .06) / .05) ** 2)
        img = over(img, (190, 214, 198), band * strength)
    shafts = np.clip(np.sin(x * 9 + .5) * .5 + .5, 0, 1) ** 3 * np.clip(.4 - y, 0, 1)
    img = screen(img, (220, 235, 200), shafts * .12)
    rng = np.random.default_rng(9)
    for _ in range(55):
        px, py = rng.random(), .25 + rng.random() * .6
        img = screen(img, (220, 255, 190), radial(x, y, px, py, .004 + rng.random() * .006) * .4)
    return img


def scene_abstract_glass() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (8, 10, 26)), (.5, (20, 22, 50)), (1, (5, 6, 16))])
    for i, (colour, seed, amp, freq) in enumerate([
            ((70, 120, 220), 111, .16, 1.2), ((120, 80, 210), 112, .13, 1.6),
            ((60, 170, 200), 113, .11, 2.1), ((150, 110, 230), 114, .1, 2.7)]):
        n = fbm(W, H, seed, base=3, octaves=6)
        centre = .35 + i * .1 + np.sin(x * freq * math.tau + n * 4) * amp
        band = np.exp(-((y - centre) / (.05 + i * .012)) ** 2)
        img = screen(img, colour, band * .35)
        edge = np.exp(-((y - centre - .045 - i * .01) / .006) ** 2)
        img = screen(img, (220, 235, 255), edge * .25)
    img = screen(img, (255, 255, 255), stars(x, y, 115, 180, .35))
    return img


def scene_midnight_blue() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (4, 8, 22)), (.45, (10, 18, 46)), (.7, (18, 30, 66)), (1, (4, 6, 16))])
    img = screen(img, (120, 150, 230), radial(x, y, .68, .18, .3) * .22)
    img = screen(img, (255, 255, 255), stars(x, y, 121, 500, .8))
    for i in range(6):
        n = fbm(W, 1, 131 + i, base=3, octaves=5)[0]
        line = .5 + i * .09 + (n - .5) * .18
        mask = smoothstep(line[None, :] - .002, line[None, :] + .002, y)
        shade = .35 - i * .045
        img = over(img, tuple(int(c * 255 * shade) for c in (.35, .45, .85)), mask * .55)
        crest = np.exp(-((y - line[None, :]) / .012) ** 2)
        img = screen(img, (140, 175, 255), crest * (.18 - i * .02))
    return img


def scene_sunset() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (36, 22, 58)), (.28, (92, 46, 82)), (.5, (188, 88, 86)),
                    (.62, (240, 148, 92)), (.7, (255, 198, 130)), (.72, (30, 22, 34)), (1, (8, 8, 16))])
    img = screen(img, (255, 210, 150), radial(x, y, .42, .69, .3) * .7)
    img = screen(img, (255, 240, 210), radial(x, y, .42, .69, .07) * .9)
    clouds = fbm(W, H, 141, base=4, octaves=5)
    img = over(img, (255, 214, 180), np.clip((clouds - .55) * 1.7, 0, 1) * .35 * (y < .68))
    img = water(img, int(H * .72), (40, 20, 40), strength=.6, ripple=1.1, seed=18)
    img = mountain(img, 151, .72, .08, (40, 24, 38), .45, (255, 170, 120), .2, 3)
    img = mountain(img, 152, .8, .07, (24, 14, 26), .3, (240, 150, 110), .2, 3)
    return img


def scene_arctic_blue() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (84, 116, 150)), (.3, (126, 158, 190)), (.55, (176, 200, 220)),
                    (.75, (140, 170, 198)), (1, (74, 104, 138))])
    img = screen(img, (255, 250, 238), radial(x, y, .34, -.05, .45) * .45)
    ice = fbm(W, H, 161, base=3, octaves=6)
    img = over(img, (226, 240, 250), np.clip((ice - .42) * 1.6, 0, 1) * .45)
    img = mountain(img, 162, .42, .16, (120, 148, 176), .5, (220, 236, 248), .4, 5, snow=.8)
    img = mountain(img, 163, .6, .14, (90, 118, 146), .35, (210, 230, 246), .35, 5, snow=.65)
    img = mountain(img, 164, .78, .1, (58, 82, 108), .2, (200, 222, 242), .3, 4, snow=.4)
    img = over(img, (240, 248, 255), np.clip(fbm(W, H, 165, base=6, octaves=4) - .58, 0, 1) * 1.2)
    return img


def scene_solar_ember() -> np.ndarray:
    x, y = grid()
    img = vertical([(0, (10, 5, 8)), (.5, (30, 10, 12)), (1, (6, 3, 6))])
    for i, seed in enumerate([171, 172, 173]):
        n = fbm(W, H, seed, base=3, octaves=6)
        centre = .18 + i * .18 + np.sin(x * (1.6 + i) + n * 5) * .1
        band = np.exp(-((y - centre) / .05) ** 2)
        colour = [(230, 110, 50), (180, 60, 40), (110, 36, 44)][i]
        img = screen(img, colour, band * (.5 - i * .09))
        edge = np.exp(-((y - centre + .04) / .006) ** 2)
        img = screen(img, (255, 200, 140), edge * .18)
    img = screen(img, (255, 140, 60), radial(x, y, -.2, .55, .55) * .22)
    img = screen(img, (255, 210, 170), stars(x, y, 174, 220, .5))
    return img


SCENES = {
    "aurora": scene_aurora,
    "alpine": scene_alpine,
    "ocean": scene_ocean,
    "space": scene_space,
    "nebula": scene_nebula,
    "japanese-night": scene_japanese_night,
    "forest": scene_forest,
    "abstract-glass": scene_abstract_glass,
    "midnight-blue": scene_midnight_blue,
    "sunset": scene_sunset,
    "arctic-blue": scene_arctic_blue,
    "solar-ember": scene_solar_ember,
}


def main() -> None:
    global W, H, OUT
    parser = argparse.ArgumentParser()
    parser.add_argument("--preview", action="store_true", help="960x540 quick render")
    parser.add_argument("--only", nargs="*", default=None, help="scene ids")
    args = parser.parse_args()
    if args.preview:
        W, H = 960, 540
        # Never overwrite the bundled 4K set with previews.
        OUT = Path(__file__).resolve().parent.parent / "build/background-preview"
    names = [n for n in (args.only or SCENES) if n in SCENES]
    print(f"Painting {len(names)} backgrounds at {W}x{H}")
    for name in names:
        finish(SCENES[name](), name)


if __name__ == "__main__":
    main()
