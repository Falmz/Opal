"""Regenerate the local completion model from public training data.

Run with Python 3.14, numpy 2.5.5, scipy 1.18.1, lightgbm 4.7.0 and rustc.
Pass a directory containing en.train, ru.train, taigaa.train ... taigae.train.
Sources and attribution are in crates/core/src/typing/WORDS.md. No test data
or user input is read. Rebuild after updating the context or written tables.
"""

import collections
import hashlib
import os
import random
import re
import struct
import subprocess
import sys
import tempfile
from array import array
from pathlib import Path

os.environ["OPENBLAS_NUM_THREADS"] = "1"
os.environ["MKL_NUM_THREADS"] = "1"
os.environ["OMP_NUM_THREADS"] = "2"

import lightgbm as lgb
import numpy as np
from scipy import sparse as sp

tools = Path(__file__).resolve().parent
words = tools.parent / "crates/core/src/typing"


def verify_sources(root):
    extra = [
        "5742b399654d5a022dbf0a0f362f1c0be4ccd34053cda366becc224db85e7188",
        "9e759614de1e361a02a5191130cc7dad00917244ccbf37d998cd6d6ba8405fa2",
        "20686b52908533f3b7609753aeb2beeb4d36eb1c84e3c8fe30cbb39c6749a3f0",
        "85cc91b958c705f5d31fc6bde3fdd13f7569cfbfbbac6ce382a5380aa3cf676c",
        "de401c0920f95757472f5ac0264be108978606658836bebe63bbf80f513a4549",
    ]
    sources = {"taiga" + letter: digest for letter, digest in zip("abcde", extra, strict=True)}
    sources.update(
        {
            "en": "6fe5692f2e02198262483daba0626efe346dd19f0ce6c3ee7728b08af9b90a9c",
            "ru": "0ae33a4bbda12697e2eb0a32af4971bda73af5852c8521744a974a316c02bab5",
        }
    )
    for name, digest in sources.items():
        file = root / (name + ".train")
        with file.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise ValueError(f"Unexpected training data in {file}")


def tasks(root):
    rng = random.Random(2109)
    for lang in ("ru", "en"):
        f = root / (lang + ".train")
        data = f.read_text(encoding="utf8")
        lex = {
            w.split(" ")[0]: int(w.split(" ")[1])
            for w in (words / (lang + "_context.txt")).read_text(encoding="utf8").splitlines()
        }
        alpha = re.compile("[а-яё]+" if lang == "ru" else "[a-z]+")
        grouped = collections.defaultdict(list)
        for line in data.split("\n\n"):
            context = []
            for row in line.splitlines():
                if not row or not row[0].isdigit():
                    continue
                fields = row.split("\t")
                if not fields[0].isdigit():
                    continue
                word = fields[1]
                w = word.lower()
                if not alpha.fullmatch(w):
                    context.clear()
                    continue
                if (
                    context
                    and len(w) >= 5
                    and w == word
                    and fields[3] in ("ADJ", "ADV", "NOUN", "VERB")
                    and 0 < lex.get(w, 0) <= 50000
                    and not 0 < lex.get(w[:-1], 0) <= 50000
                ):
                    grouped[w].append(" ".join(context[-4:]))
                context.append(word)
        items = list(grouped)
        rng.shuffle(items)
        for word in items:
            rng.shuffle(grouped[word])
            lengths = {2, 3, len(word) - 1, len(word) - 2, len(word) - 3}
            for n in sorted(lengths):
                for sample in grouped[word][: (4 if n <= 3 else 1)]:
                    yield (sample, word[:n], word)
                if n >= 3 or rng.random() < 0.4:
                    yield ("", word[:n], word)


def vocab_usage(language, root):
    vocab = collections.defaultdict(lambda: [0, 0, 0])
    for line in (root / (language + ".train")).read_text(encoding="utf8").splitlines():
        if not line or not line[0].isdigit():
            continue
        fields = line.split("\t")
        if not fields[0].isdigit():
            continue
        word = fields[1].lower()
        counts = vocab[word]
        if fields[3] in ("VERB", "NOUN", "ADV", "ADJ"):
            counts[0] += 1
        elif fields[3] == "PROPN":
            counts[1] += 1
        else:
            counts[2] += 1
    return vocab


def genre_counts(root):
    counts = collections.defaultdict(lambda: [0] * 5)
    for line in (root / "en.train").open(encoding="utf8"):
        if line.startswith("# sent_id"):
            k = ["email", "reviews", "answers", "newsgroup", "weblog"].index(line.split(" = ")[1].split("-")[0])
        if line[:1].isdigit():
            fields = line.split("\t")
            if fields[0].isdigit() and fields[3] in ("ADJ", "NOUN", "ADV", "VERB"):
                counts[fields[1].lower()][k] += 1
    return counts


def extra_usage(root, lex):
    for part in "abcde":
        genre = ""
        with (root / ("taiga" + part + ".train")).open(encoding="utf8") as f:
            for s in f:
                if s.startswith("# genre = "):
                    genre = s.split(" = ")[1].strip()
                if not s[:1].isdigit():
                    continue
                flds = s.split("\t")
                if not flds[0].isdigit():
                    continue
                w = flds[1].lower()
                if w not in lex:
                    continue
                content = flds[3] in ("ADJ", "ADV", "VERB", "NOUN")
                c = lex[w]
                c[0 if content else 1 if flds[3] == "PROPN" else 2] += 1
                if content:
                    c[3 if genre.startswith("nonfiction") else 4 if genre == "fiction-kids" else 5] += 1
    return lex


def export_trees(model, path):
    """Each eight-byte record contains a feature ID, right child offset and threshold.
    Left children immediately follow their parent. A leaf holds a logit adjustment.
    """
    tree_info = model.dump_model()["tree_info"]
    buf = bytearray()

    def encode(node):
        if "leaf_value" in node:
            return struct.pack("<HHf", 65535, 0, node["leaf_value"])
        assert node["decision_type"] == "<="
        left = encode(node["left_child"])
        right = encode(node["right_child"])
        # Round downward so that a threshold between adjacent f32s splits them.
        value = node["threshold"]
        if np.float32(value).item() > value:
            value = np.nextafter(np.float32(value), np.float32(-np.inf))
        return struct.pack("<HHf", node["split_feature"], 1 + len(left) // 8, value) + left + right

    for tr in tree_info:
        tree = encode(tr["tree_structure"])
        buf += struct.pack("<I", len(tree)) + tree
    path.write_bytes(buf)


def lexical_table(root, lang):
    """Relative usage in writing and conversation. Personal names get less weight."""
    g = vocab_usage(lang, root)
    genres = genre_counts(root) if lang == "en" else {}
    vocab = {
        row.split()[0]: int(row.split()[1])
        for row in (words / (lang + "_context.txt")).read_text(encoding="utf8").splitlines()
        if 0 < int(row.split()[1]) <= 50000
    }
    ru = extra_usage(root, {w: [0] * 6 for w in vocab}) if lang == "ru" else {}
    weights = np.ones((50000, 2), dtype="<f4")
    for w, r in vocab.items():
        c, a, z = g[w]
        co, names, fn, _, kids, _ = ru.get(w, [0] * 6)
        _, reviews, answers, _, _ = genres.get(w, [0] * 5)
        short = (1 + c) / (1 + c + 3 * (a + z)) * (4 if c else 1)
        short *= (
            (1 + kids) ** 0.4
            * ((1 + co) / (1 + co + names + fn)) ** 0.5
            * (1 + answers) ** 0.4
            * (1 + reviews) ** 0.12
        )
        context = ((1 + c) / (1 + c + 2 * (a + z))) ** 0.8 * (1 + min(c, 20)) ** 0.25 * (2 if c else 1)
        weights[r - 1] = short, context
    return np.rint(weights * 1024).clip(1, 65535).astype("<u2").tobytes()


def normalize(mat):
    return mat / (np.linalg.norm(mat, axis=1)[:, None] + 1e-10)


def frequencies(lang):
    ranks = np.array(
        [int(s.split()[1]) for s in (words / (lang + "_context.txt")).read_text(encoding="utf8").splitlines()],
        dtype=np.int32,
    )
    table = np.fromfile(words / (lang + "_written.bin"), dtype="<u4")
    rows = table[: 2 * len(ranks) + 2].reshape(-1, 2)
    edges = table[2 * len(ranks) + 2 :]
    a = ranks[np.repeat(np.arange(len(ranks)), np.diff(rows[:, 1]).astype(int))]
    b = ranks[edges & 0x3FFFF]
    data = (edges >> 18).astype(np.float32)
    mask = (a > 0) & (a <= 50000) & (b > 0) & (b <= 50000)
    mat = sp.csr_matrix((data[mask], (a[mask] - 1, b[mask] - 1)), shape=(50000, 50000))
    raw = iter((words / (lang + "_context.bin")).read_bytes())
    src, dst, values = array("i"), array("i"), array("f")
    base = 0
    for byte in raw:
        d = byte & 127
        p = 7
        while byte >= 128:
            byte = next(raw)
            d |= (byte & 127) << p
            p += 7
        base += d >> 1
        if base >= 1 << 40:
            break
        v = 1
        if d & 1:
            v = next(raw)
            if v == 128:
                v = next(raw) + (next(raw) << 8)
        src.append((base >> 20) - 1)
        dst.append((base & 0xFFFFF) - 1)
        values.append(v)
    a = ranks[src]
    b = ranks[dst]
    mask = (a > 0) & (a <= 50000) & (b > 0) & (b <= 50000)
    speech = sp.csr_matrix((np.array(values)[mask], (a[mask] - 1, b[mask] - 1)), shape=mat.shape)
    return speech, mat


def vectors(lang):
    rng = np.random.default_rng(453)
    speech, write = frequencies(lang)
    M = speech + write * (0.45 if lang == "ru" else 0.23)
    ls = np.asarray(M.sum(axis=1))[:, 0]
    rs = np.asarray(M.sum(axis=0))[0]
    M.data **= 0.6
    H = sp.diags((ls + 8) ** (-0.38)) @ M @ sp.diags((rs + 8) ** (-0.38))
    x = rng.standard_normal((50000, 48), dtype="f")
    for _ in range(4):
        q, _ = np.linalg.qr(H @ x)
        x = H.T @ q
    v, s, u = np.linalg.svd(x, full_matrices=False)
    p = normalize((q @ u.T)[:, :28] * s[:28] ** 0.25)
    n = normalize(v[:, :28] * s[:28] ** 0.25)
    pairs = np.hstack((p, n))
    return np.rint(np.clip(pairs, -1, 1) * 127).astype("i1")


def taginfo(lang):
    from collections import defaultdict

    vocab = {}
    for s in (words / (lang + "_context.txt")).read_text(encoding="utf8").splitlines():
        w, r, _ = s.split()
        if 0 < int(r) <= 50000:
            vocab[w.replace("ё", "е")] = int(r) - 1
    tags = defaultdict(set)
    if lang == "ru":
        paradigms, stems = (words / "forms.txt").read_text(encoding="utf8").replace("ё", "е").split("\n\n")
        classes = [
            list(dict.fromkeys((p.split(":")[0][:3], p.split(":")[1]) for p in s.split()))
            for s in paradigms.splitlines()
        ]
        for row in stems.splitlines():
            base, index = row.rsplit(" ", 1)
            cl = classes[int(index)]
            for tag, end in cl:
                w = base + end
                if w in vocab:
                    tags[w].add(tag)
    else:
        for w in vocab:
            for e in (
                "ing",
                "tion",
                "ness",
                "ment",
                "ly",
                "ed",
                "er",
                "es",
                "est",
                "ous",
                "ive",
                "able",
                "s",
                "ity",
                "al",
            ):
                if w.endswith(e) and len(w) > len(e) + 2:
                    tags[w].add(e)
                    break
    idx = {a: i for i, a in enumerate(sorted({t for v in tags.values() for t in v}))}
    T = np.zeros((50000, len(idx) + 1), dtype="f")
    for w, i in vocab.items():
        if not tags[w]:
            T[i, -1] = 1
        for t in tags[w]:
            T[i, idx[t]] = 1.0 / len(tags[w])
    return T


def class_probs(lang):
    speech, printed = frequencies(lang)
    M = speech + printed * (0.4 if lang == "ru" else 0.18)
    M.data **= 0.75
    T = taginfo(lang)
    # Matrices of next and previous syntactic class distributions per word.
    right = M @ T
    left = M.T @ T

    def encode(H):
        h = H / (H.sum(axis=1)[:, None] + 1e-8)
        prior = (H.sum(axis=0) + 1) / (1 + H.sum())
        features = np.sqrt(h[:, :] / (prior**0.5))
        return features

    lr = encode(right)
    rl = encode(left)
    base = np.concatenate((T * 4.0, lr, rl), axis=1)
    # Each word belongs to a class of terms used in similar syntactic positions.
    rng = np.random.default_rng(0)
    K = 224
    Z = normalize(base)
    C = Z[rng.choice(len(Z), size=K, replace=False)]
    for _ in range(10):
        labels = (Z @ C.T).argmax(axis=1)
        mat = sp.csr_matrix((np.ones(len(Z), "f"), (labels, np.arange(len(Z)))), shape=(K, len(Z)))
        C = normalize(mat @ Z)
    grouping = mat @ M @ mat.T

    def pack(P, need=4):
        f = P.sum(axis=1)[:, None] + need
        d = np.log((P + 0.03) / f)
        return np.clip(np.rint(255 + 12 * d), 0, 255).astype("u1")

    ma = grouping.toarray()
    joint = np.vstack([pack(ma), pack(ma.T)])
    density = np.log1p(np.asarray(M.sum(axis=0))[0])
    target = np.rint(np.clip(density, 0, 15.9) * 16).astype("u1")
    return labels.astype("u1").tobytes() + target.tobytes() + joint.tobytes()


def train(root, tmp):
    # Compile the same extractor used for inference, including the fresh
    # word vectors and class tables. No Rust toolchain is needed at runtime.
    exe = tmp / ("typing_rows.exe" if os.name == "nt" else "typing_rows")
    subprocess.run(
        [
            "rustc",
            "--edition",
            "2021",
            "-C",
            "opt-level=3",
            "-C",
            "codegen-units=2",
            "-o",
            str(exe),
            str(tools / "typing_rows.rs"),
        ],
        check=True,
        cwd=tmp,
    )
    with (tmp / "train.tsv").open("w", encoding="utf8", newline="\n") as f:
        for context, prefix, word in tasks(root):
            f.write(f"{context}\t{prefix}\t{word}\n")
    with (tmp / "train.tsv").open("rb") as f, (tmp / "train.dat").open("wb") as g:
        subprocess.run([str(exe)], stdin=f, stdout=g, check=True, cwd=tmp)

    # Query ID, vocabulary ID and label precede the 55 model inputs.
    data = np.fromfile(tmp / "train.dat", dtype="<f4").reshape(-1, 58)
    print(f"Training on {len(data):,} candidates", flush=True)
    matrix = lgb.Dataset(np.ascontiguousarray(data[:, 3:]), label=data[:, 2].copy(), params={"max_bin": 64})
    del data
    params = {
        "objective": "binary",
        "learning_rate": 0.12,
        "num_leaves": 26,
        "max_depth": 6,
        "num_threads": 2,
        "verbosity": -1,
        "max_bin": 64,
        "min_data_in_leaf": 90,
        "lambda_l2": 2,
        "feature_fraction": 0.86,
        "force_col_wise": True,
    }
    model = lgb.train(params, matrix, num_boost_round=125)
    export_trees(model, words / "rank.bin")


def main(root):
    verify_sources(root)
    for lang in ["ru", "en"]:
        vectors(lang).tofile(words / (lang + ".vec"))
        (words / (lang + ".pos")).write_bytes(class_probs(lang))
        (words / (lang + ".weights")).write_bytes(lexical_table(root, lang))
    with tempfile.TemporaryDirectory() as d:
        train(root, Path(d))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python build_typing_precision.py <training-directory>")
    main(Path(sys.argv[1]).resolve())
