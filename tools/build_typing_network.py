"""Rebuild the offline Russian completion model from a local FineWeb2 shard.

Usage: py -B tools/build_typing_network.py PATH_TO_000_00000.parquet
Requires rustc and duckdb 2.0.1. See WORDS.md for the pinned input and credits.
"""
from pathlib import Path
import subprocess
import sys
import tempfile

import duckdb

TOOLS = Path(__file__).resolve().parent
TYPING = TOOLS.parent / "crates/core/src/typing"
VOCAB = TYPING / "ru_context.txt"
ROWS = 630_000
BATCH = 5_000


def compile_tool(work, name):
    binary = work / (name + ".exe" if sys.platform == "win32" else name)
    subprocess.run([
        "rustc", "--edition=2021", "-O", "-C", "target-cpu=native", "-C", "codegen-units=1",
        TOOLS / f"{name}_typing_network.rs", "-o", binary,
    ], cwd=work, check=True)
    return binary


def extract(source, tool, words):
    sql = ("select text from read_parquet(?, file_row_number=true) "
           "where file_row_number>=? and file_row_number<?")
    with duckdb.connect(config={"threads": "1"}) as reader, words.open("wb") as output:
        with subprocess.Popen([tool, VOCAB], stdin=subprocess.PIPE, stdout=output) as child:
            for first in range(0, ROWS, BATCH):
                query = reader.execute(sql, [str(source), first, first + BATCH])
                count = 0
                while batch := query.fetchmany(250):
                    for (text,) in batch:
                        child.stdin.write(text.encode("utf-8") + b"\n")
                    count += len(batch)
                if count != BATCH:
                    raise ValueError(f"Incomplete FineWeb2 shard at row {first + count}")
            child.stdin.close()
            if child.wait() != 0:
                raise RuntimeError("Russian training data extraction failed")


def build(source):
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        extractor = compile_tool(work, "extract")
        trainer = compile_tool(work, "train")
        words = work / "words.dat"
        extract(source, extractor, words)
        subprocess.run([trainer, VOCAB, words, "large"], cwd=work, check=True)
        (TYPING / "ru_network.bin").write_bytes((work / "large4.bin").read_bytes())


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve(strict=True))
