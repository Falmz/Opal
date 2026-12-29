"""Compare screenshot font matching on Windows.

Run with Python and Pillow, e.g. py tests/editor-fonts.py <old.exe> <new.exe>.
By default all 42 cases run. Pass --original-only to run the first seven.
Requires Windows OCR for English and Russian. The EXEs operate on identical
temporary PNGs using the editor's export path. No desktop capture or clipboard.
"""

import argparse
import hashlib
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import NamedTuple, Optional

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


# The two additional groups were drawn as whole lines. Keep their original
# colours, padding, sizes, line placement and rasterisation settings.
CHECK = [
    ("Segoe UI", "segoeui", 16, "en", "Project status ready", "done"),
    ("Segoe UI", "segoeuib", 25, "ru", "Загрузить новый документ", "файл"),
    ("Segoe UI", "segoeuii", 37, "en", "Return next Tuesday", "Friday"),
    ("Arial", "ariali", 21, "ru", "Время для отдыха", "спорта"),
    ("Arial", "arial", 31, "en", "Choose your language", "region"),
    ("Arial", "arialbd", 42, "ru", "Открыть список задач", "дел"),
    ("Times New Roman", "timesbd", 22, "en", "Read more stories", "news"),
    ("Times New Roman", "timesi", 34, "ru", "Дорога вдоль берега", "реки"),
    ("Times New Roman", "times", 44, "en", "Welcome to London", "Paris"),
    ("Tahoma", "tahoma", 18, "ru", "Создать новую папку", "тему"),
    ("Tahoma", "tahomabd", 28, "en", "Show recent messages", "files"),
    ("Tahoma", "tahoma", 39, "ru", "Проверка связи завершена", "начата"),
    ("Verdana", "verdanab", 19, "en", "Invite team members", "guests"),
    ("Verdana", "verdana", 29, "ru", "Выберите способ оплаты", "связи"),
    ("Verdana", "verdanai", 40, "en", "Explore the mountains", "city"),
    ("Consolas", "consola", 20, "ru", "Изменить путь проекта", "файла"),
    ("Consolas", "consolab", 27, "en", "Current build stable", "beta"),
    ("Consolas", "consolai", 33, "ru", "Показать все команды", "логи"),
    ("Calibri", "calibri", 17, "en", "View weekly report", "plan"),
    ("Calibri", "calibrii", 30, "ru", "Расписание на завтра", "среду"),
    ("Calibri", "calibrib", 36, "en", "Open shared calendar", "notes"),
]
CHECK_COLORS = [
    ("#F6F8FC", "#1F354E"), ("#151B24", "#DEE9F8"), ("#FAF6EF", "#7C3742"),
    ("#202920", "#B4EBDB"), ("#FFFFFF", "#315A9C"), ("#2C2239", "#FADAA1"),
]

# The last flag selects unantialiased text on a two-colour background.
FRESH = [
    ("Segoe UI", "segoeui", 15, "ru", "Добавить номер телефона", "карты", True),
    ("Segoe UI", "segoeuib", 36, "en", "Find nearby restaurants", "cafes", False),
    ("Arial", "arial", 17, "en", "Select destination folder", "disk", True),
    ("Arial", "ariali", 29, "ru", "На главной странице", "сцене", False),
    ("Times New Roman", "times", 20, "ru", "Для новых читателей", "гостей", False),
    ("Times New Roman", "timesbd", 39, "en", "Discover hidden treasures", "trails", True),
    ("Tahoma", "tahomabd", 14, "en", "Enable automatic updates", "sync", False),
    ("Tahoma", "tahoma", 32, "ru", "Данные успешно сохранены", "удалены", True),
    ("Verdana", "verdana", 16, "ru", "Вход по паролю", "коду", False),
    ("Verdana", "verdanab", 28, "en", "Browse available courses", "books", False),
    ("Consolas", "consola", 19, "en", "Set network timeout", "mode", True),
    ("Consolas", "consolab", 30, "ru", "Установить версию системы", "пакета", False),
    ("Calibri", "calibri", 21, "ru", "Разрешить показ уведомлений", "писем", False),
    ("Calibri", "calibrii", 40, "en", "Start your journey", "trip", False),
]
FRESH_COLORS = [
    ("#ECF1F7", "#293847"), ("#1A2332", "#BCDFF2"), ("#F9F8F1", "#43382D"),
    ("#1D2A24", "#BEF4D6"), ("#FCFCFC", "#27599D"), ("#2B2038", "#FFDBAC"),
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


class Sample(NamedTuple):
    path: Path
    lang: str
    word: str
    replacement: str
    expected: str
    size: int
    box: tuple
    new_box: Optional[tuple] = None
    color: Optional[str] = None


def original_sample(index, path):
    _, expected, size, color, _, _, word, replacement = CASES[index]
    lang = "ru" if re.search("[а-яё]", word, re.I) else "en"
    box, new_box = fixture(index, path)
    return Sample(path, lang, word, replacement, expected, size, box, new_box, color)


def line_sample(index, path, *, fresh):
    if fresh:
        family, file, size, lang, phrase, replacement, binary = FRESH[index]
        palette, pad_x, pad_y, extra_height = FRESH_COLORS, 1.6, 1.1, 20
    else:
        family, file, size, lang, phrase, replacement = CHECK[index]
        palette, pad_x, pad_y, extra_height = CHECK_COLORS, 1.4, 0.95, 16
        binary = False
    face = font(file, size)
    name, style = face.getname()
    assert name == family, (name, family)
    expected = family
    if "bold" in style.lower():
        expected += " Bold"
    if "italic" in style.lower():
        expected += " Italic"

    prefix, word = phrase.rsplit(" ", 1)
    x, y = round(size * pad_x), round(size * pad_y)
    start = x + round(face.getlength(prefix + " "))
    width = start + round(max(face.getlength(word), face.getlength(replacement))) + x + size
    height = 3 * size + extra_height
    bg, fg = palette[index % len(palette)]
    image = Image.new("RGB", (width, height), bg)
    draw = ImageDraw.Draw(image)
    if binary:
        draw.fontmode = "1"
    draw.text((x, y), phrase, font=face, fill=fg)
    box = draw.textbbox((start, y), word, font=face)
    assert 0 < box[0] < box[2] < width and 0 < box[1] < box[3] < height
    assert draw.textbbox((x, y), prefix, font=face)[2] < box[0]
    image.save(path)
    return Sample(path, lang, word, replacement, expected, size, box)


def samples(root, original_only):
    groups = {"original": [original_sample(i, root / f"sample-{i}.png") for i in range(len(CASES))]}
    if not original_only:
        for name, cases in [("check", CHECK), ("fresh", FRESH)]:
            folder = root / name
            folder.mkdir()
            groups[name] = [
                line_sample(i, folder / f"{i + 1:02}.png", fresh=name == "fresh")
                for i in range(len(cases))
            ]
    return groups


def run(exe, *args):
    result = subprocess.run([exe, *args], capture_output=True, timeout=35, check=True)
    return result.stdout.decode("utf-8").strip()


def family(style):
    return style.removesuffix(" Italic").removesuffix(" Bold")


def examine(exe, sample, target):
    path, lang, word, replacement, expected, size, (x, y, r, b), new_box, color = sample
    point = f"at={(x+r)//2},{(y+b)//2}"
    digest = hashlib.sha256(path.read_bytes()).digest()
    style = run(exe, "--render", "editor-replace", target, f"wall={path}",
                point, f"replace={replacement}", lang, "image-only")
    found, pixels, rgb = [part.strip() for part in style.split("·")]
    actual = int(pixels.removesuffix(" px"))
    assert hashlib.sha256(path.read_bytes()).digest() == digest, "original overwritten"
    # Only the original seven included colour, second OCR and bounds checks.
    if new_box is not None:
        assert rgb.upper() == color, (word, rgb, color)
        assert replacement.casefold() in run(exe, "--ocr", target, lang).casefold(), word
    with Image.open(target) as edited, Image.open(path) as original:
        assert edited.format == "PNG" and edited.size == original.size
        changed = ImageChops.difference(edited.convert("RGB"), original).getbbox()
        assert changed, (word, "unchanged export")
        if new_box is not None:
            left, top, right, bottom = new_box
            assert changed[0] >= min(left, x) - 5 and changed[1] >= min(y, top) - 5
            assert changed[2] <= max(right, r) + 5 and changed[3] <= max(bottom, b) + 5
    print(f"  {word:12} {expected} {size}px -> {found} {actual}px")
    return family(found) == family(expected), found == expected, size == actual, abs(actual - size)


def summary(label, rows):
    families, styles, sizes, errors = zip(*rows)
    both = sum(style and size for style, size in zip(styles, sizes))
    print(f"{label}: {len(rows)} cases, family {sum(families)}, full style {sum(styles)}, "
          f"size {sum(sizes)}, both {both}, mean absolute error {sum(errors)/len(rows):.2f}px")


def main():
    # Windows pipes may otherwise default to a code page without Cyrillic.
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--original-only", action="store_true", help="run just the original seven cases")
    parser.add_argument("executables", nargs="+", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="opal-fonts-") as directory:
        root = Path(directory)
        groups = samples(root, args.original_only)
        for n, exe in enumerate(args.executables):
            exe = exe.resolve(strict=True)
            print(run(exe, "--version"))
            totals = []
            for name, group in groups.items():
                print(f"{name}: expected -> found")
                rows = [
                    examine(exe, sample, root / f"result-{n}-{name}-{i}.png")
                    for i, sample in enumerate(group)
                ]
                summary(name, rows)
                totals.extend(rows)
            summary("total", totals)


if __name__ == "__main__":
    main()
