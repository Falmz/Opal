"""Build written-language statistics from two local Parquet shards.

Usage: py -B tools/build_typing_written.py PATH_TO_DATA
Requires Rust and duckdb 2.0.1. See WORDS.md for URLs, attribution and licences.
The optional build tools are independent of the Windows application.
"""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

import duckdb

TOOLS = Path(__file__).resolve().parent
TYPING = TOOLS.parent / 'crates/core/src/typing'
SHARDS = {
    "ru": ("train-00007-of-00021.parquet", "39b59952cd92a148b301f4d2b3ae1fb71e4caab987c6abe278f0dbdf0b01bb88"),
    "en": ("train-00007-of-00041.parquet", "adebba8b075444923ba42ed6214fe205efc756c773f440d98cbdd88a33597c2c"),
}


def build(directory):
    config = {"memory_limit": "256MB", "threads": "1"}
    with tempfile.TemporaryDirectory() as work, duckdb.connect(config=config) as reader:
        tool = Path(work) / ("count.exe" if sys.platform == "win32" else "count")
        subprocess.run(["rustc", "--edition=2021", "-O", str(TOOLS / "count_written.rs"), "-o", str(tool)],
                       cwd=work, check=True)
        for lang, (filename, digest) in SHARDS.items():
            source = directory / filename
            with source.open("rb") as f:
                if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                    raise ValueError(f"Unexpected source version for {filename}")
            query = reader.execute("select text from read_parquet(?)", [str(source)])
            target = TYPING / (lang + "_written.bin")
            words = TYPING / (lang + "_context.txt")
            result = Path(work) / target.name
            with subprocess.Popen([str(tool), str(words), str(result), "2"], stdin=subprocess.PIPE) as child:
                while batch := query.fetchmany(128):
                    for row in batch:
                        child.stdin.write(row[0].encode("utf8") + b"\n")
                child.stdin.close()
                if child.wait() != 0:
                    raise RuntimeError("Word pair counter failed")
            target.write_bytes(result.read_bytes())


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve())
