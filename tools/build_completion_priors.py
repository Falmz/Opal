"""Build calibrated word-completion priors without loading evaluation examples.

Run after build_typing_precision.py. See WORDS.md for the input names.
Only the Python standard library is needed here.
"""

import bz2
import hashlib
import json
import math
import re
import struct
import sys
from collections import Counter
from pathlib import Path

WORDS = Path(__file__).resolve().parents[1] / "crates/core/src/typing"
SOURCES = {
    "eng.bz2": "97eeb4cdb9ea60c4c90501fbf50b39896e2effa99bf44690da876e5b74f83ebf",
    "rus.bz2": "9cc6f191921d070eabb2b8d3f72d34bee9f20d7a63652c60d37597c83dad376b",
    "MultidomainGoldtrain.json": "bdaf9f450ded1b7f0e95741f17f8349aca3db73ef1314d91b2854471b4338b22",
    "RUSpellRUtrain.json": "5abf7c38ee25f5085f820704bf9b737d57392e3c079b25d3192d3f404c505d73",
    "ru.train": "0ae33a4bbda12697e2eb0a32af4971bda73af5852c8521744a974a316c02bab5",
    "taigaa.train": "5742b399654d5a022dbf0a0f362f1c0be4ccd34053cda366becc224db85e7188",
    "taigab.train": "9e759614de1e361a02a5191130cc7dad00917244ccbf37d998cd6d6ba8405fa2",
    "taigac.train": "20686b52908533f3b7609753aeb2beeb4d36eb1c84e3c8fe30cbb39c6749a3f0",
    "taigad.train": "85cc91b958c705f5d31fc6bde3fdd13f7569cfbfbbac6ce382a5380aa3cf676c",
    "taigae.train": "de401c0920f95757472f5ac0264be108978606658836bebe63bbf80f513a4549",
}


def annotated_counts(root):
    """Discount names and function words in isolated Russian suggestions."""
    total, middle, corrected = Counter(), Counter(), Counter()
    for name in SOURCES:
        if name.endswith(".train"):
            with (root / name).open(encoding="utf8") as rows:
                position = 0
                for row in rows:
                    if not row[:1].isdigit():
                        position = 0
                        continue
                    fields = row.split("\t")
                    if not fields[0].isdigit():
                        continue
                    word = fields[1].lower()
                    if not word.isalpha():
                        position = 0
                        continue
                    total[word] += 1
                    if position >= 2 and fields[3] in ("ADJ", "ADV", "NOUN", "VERB"):
                        middle[word] += 1
                    position += 1
        elif name.endswith(".json"):
            with (root / name).open(encoding="utf8") as rows:
                for row in rows:
                    tokens = re.findall(r"[а-яёА-ЯЁ]+", json.loads(row)["correction"])
                    corrected.update(w for w in tokens if w.islower())
    return total, middle, corrected


def speech(root, lang):
    """Estimate how often a word opens a sentence, and how often it occurs inside one."""
    alphabet = re.compile("[a-z]+" if lang == "en" else "[а-яё]+", re.I)
    path = root / ("eng.bz2" if lang == "en" else "rus.bz2")
    count, start, middle, upper = Counter(), Counter(), Counter(), Counter()
    with bz2.open(path, "rt", encoding="utf8") as rows:
        for row in rows:
            tokens = alphabet.findall(row.rstrip().split("\t", 2)[2])
            if len(tokens) < 2:
                continue
            start[tokens[0].lower()] += 1
            for pos, token in enumerate(tokens):
                word = token.lower()
                count[word] += 1
                if pos and word != token:
                    upper[word] += 1
                elif pos >= 2:
                    middle[word] += 1
    return count, start, middle, upper


def build(root):
    for name, digest in SOURCES.items():
        with (root / name).open("rb") as src:
            if hashlib.file_digest(src, "sha256").hexdigest() != digest:
                raise ValueError(f"Unexpected input file {name}")

    total, inside, corrected = annotated_counts(root)
    for lang in ("en", "ru"):
        count, start, middle, upper = speech(root, lang)
        vocab = (WORDS / f"{lang}_context.txt").read_text(encoding="utf8").splitlines()
        openings = bytearray()
        weights = bytearray(50000 * 2)
        base = (WORDS / f"{lang}.weights").read_bytes()
        for line in vocab:
            w, order, _ = line.split()
            rank = int(order)
            # One byte per vocabulary ID. Natural log odds, with a neutral prior for rare words.
            opening = math.log(6 * (start[w] + 1) / (count[w] + 10))
            openings.append(max(0, min(255, round(192 + 32 * opening))))
            if not 1 <= rank <= 50000:
                continue
            prior = struct.unpack_from("<H", base, (rank - 1) * 4)[0] / 1024
            if lang == "ru":
                dialog = (1 + middle[w]) / (1 + count[w] + upper[w])
                annotated = (1 + inside[w]) / (1 + total[w])
                weight = prior ** 0.7 * (dialog * annotated) ** 0.4 * (1 + corrected[w]) ** 0.2
            else:
                weight = prior ** 0.55
            struct.pack_into("<H", weights, 2 * (rank - 1), min(65535, max(1, round(weight * 1024))))
        (WORDS / f"{lang}_completion.bin").write_bytes(weights + openings)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python build_completion_priors.py <training-directory>")
    build(Path(sys.argv[1]))
