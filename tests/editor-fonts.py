"""Compare screenshot font matching on Windows.

Run with Python and Pillow, e.g. py tests/editor-fonts.py <old.exe> <new.exe>.
Requires Windows OCR for English and Russian. The EXEs operate on identical
temporary PNGs using the editor's export path. No desktop capture or clipboard.
"""

import argparse
import hashlib
import os
import re
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFont


# Keep these seven inputs stable across versions. File names and expected
# styles are used only here. Opal receives a bitmap, position and new text.
CASES = [
    ("segoeui", "Segoe UI", 30, "#08766B", "#F8F9FC", "Переносим прогулку на ", "среду", "пятницу"),
    ("segoeui", "Segoe UI", 30, "#65E2C4", "#192434", "We moved our walk to ", "Monday", "Friday"),
    ("segoeui", "Segoe UI", 19, "#20283D", "#F4F3EB", "Дорога через ", "поле", "лес"),
    ("arialbd", "Arial Bold", 34, "#FFD397", "#163041", "Встреча у ", "театра", "фонтана"),
    ("times", "Times New Roman", 39, "#73324B", "#FEF5E7", "A walk by the ", "river", "lake"),
    ("consola", "Consolas", 26, "#A2F2BE", "#0F2125", "File name ", "sample", "result"),
    ("ariali", "Arial Italic", 32, "#344589", "#FFF6EA", "Письмо для ", "Олега", "Ивана"),
]


def font(file, size):
    # Force BASIC even if this Pillow build has libraqm.
    return ImageFont.truetype(
        str(Path(os.environ["WINDIR"]) / "Fonts" / (file + ".ttf")), size,
        layout_engine=ImageFont.Layout.BASIC,
    )


def fixture(index, path):
    face, _, size, ink, bg, prefix, original, replacement = CASES[index]
    image = Image.new("RGB", (860, 440 if index < 2 else 134), bg)
    draw = ImageDraw.Draw(image)
    if index < 2:
        if index == 0:
            title, body, rule = "#182539", "#354866", "#D3DDE8"
            heading = "Прогулка у озера"
            lines = [
                "Встречаемся у старой мельницы в 10:30.",
                "Оттуда выйдем на тропу вдоль берега.",
                "Возьмём чай и пледы для пикника.",
            ]
        else:
            title, body, rule = "#F5F9FE", "#BFD2EB", "#34465A"
            heading = "A walk by the lake"
            lines = [
                "Meet at the old mill at 10:30.",
                "From there, we’ll follow the lakeside trail.",
                "Bring tea and a picnic blanket.",
            ]
        draw.text((56, 42), heading, title, font("seguisb", 44))
        draw.rectangle((56, 120, 804, 121), fill=rule)
        draw.rounded_rectangle((56, 118, 144, 122), 2, fill=ink)
        for row, text in enumerate(lines):
            draw.text((56, 226 + row * 54), text, body, font("segoeui", 26))
    f = font(face, size)
    y = 154 if index < 2 else 36
    draw.text((56, y), prefix, ink, f)
    origin = (round(56 + draw.textlength(prefix, font=f)), y)
    draw.text(origin, original, ink, f)
    image.save(path)
    return [draw.textbbox(origin, word, font=f) for word in (original, replacement)]


def run(exe, *args):
    result = subprocess.run([exe, *args], capture_output=True, timeout=35, check=True)
    return result.stdout.decode("utf-8").strip()


def examine(exe, case, path, boxes, target):
    _, expected, size, color, _, _, word, replacement = case
    lang = "ru" if re.search("[а-яё]", word, re.I) else "en"
    (x, y, r, b), (left, top, right, bottom) = boxes
    point = f"at={(x+r)//2},{(y+b)//2}"
    digest = hashlib.sha256(path.read_bytes()).digest()
    style = run(exe, "--render", "editor-replace", target, f"wall={path}",
                point, f"replace={replacement}", lang, "image-only")
    family, pixels, rgb = [part.strip() for part in style.split("·")]
    actual = int(pixels.removesuffix(" px"))
    assert hashlib.sha256(path.read_bytes()).digest() == digest, "original overwritten"
    assert rgb.upper() == color, (word, rgb, color)
    assert replacement.casefold() in run(exe, "--ocr", target, lang).casefold(), word
    with Image.open(target) as edited, Image.open(path) as original:
        assert edited.size == original.size
        changed = ImageChops.difference(edited.convert("RGB"), original).getbbox()
        assert changed and changed[0] >= min(left, x) - 5 and changed[1] >= min(y, top) - 5
        assert changed[2] <= max(right, r) + 5 and changed[3] <= max(bottom, b) + 5
    print(f"  {word:10} {expected} {size}px -> {family} {actual}px")
    return family == expected, size == actual, abs(actual - size)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executables", nargs="+", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="opal-fonts-") as directory:
        root = Path(directory)
        sources = [root / f"sample-{i}.png" for i in range(len(CASES))]
        boxes = [fixture(i, path) for i, path in enumerate(sources)]
        for n, exe in enumerate(args.executables):
            exe = exe.resolve(strict=True)
            print(run(exe, "--version"))
            rows = [
                examine(exe, case, sources[i], boxes[i], root / f"result-{n}-{i}.png")
                for i, case in enumerate(CASES)
            ]
            faces, sizes, errors = zip(*rows)
            both = sum(face and size for face, size in zip(faces, sizes))
            print(f"  {len(rows)} cases, face {sum(faces)}, size {sum(sizes)}, "
                  f"both {both}, mean absolute error {sum(errors)/len(rows):.2f}px")


if __name__ == "__main__":
    main()
