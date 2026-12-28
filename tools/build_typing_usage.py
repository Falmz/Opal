"""Build a compact membership index of established spellings, not a list of corrections.
Requires wordfreq==3.1.1 and msgpack. See WORDS.md for attribution.
"""
import gzip
from importlib.util import find_spec
from pathlib import Path
import re
import struct
import msgpack

DATA = Path(find_spec("wordfreq").origin).parent / "data"
OUT = Path(__file__).resolve().parents[1] / "crates/core/src/typing"


def fingerprint(s):
    # 48-bit FNV-1a. A collision can only suppress a suggestion.
    h=14695981039346656037
    for byte in s.encode('utf8'):
        h=((h^byte)*1099511628211)&0xffffffffffff
    return h


entries = {}
for lang, alphabet in [('ru','[а-яё]+'),('en','[a-z]+')]:
    with gzip.open(DATA/f'large_{lang}.msgpack.gz') as f:
        buckets=msgpack.unpackb(f.read(),raw=False)
    for rank,bucket in enumerate(buckets[1:]):
        for w in bucket:
            if 2<=len(w)<=24 and re.fullmatch(alphabet,w):
                entries.setdefault(fingerprint(w), rank)
with (OUT/'usage.bin').open('wb') as f:
    for key in sorted(entries):
        f.write(struct.pack('<Q', (key<<16) | entries[key]))
print(len(entries))
