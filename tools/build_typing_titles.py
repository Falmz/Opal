"""Build the offline uncommon-word membership index. See WORDS.md."""
import gzip
import re
import hashlib
import sys
import struct
from pathlib import Path

OUT=Path(__file__).resolve().parents[1]/'crates/core/src/typing'
source=Path(sys.argv[1])
# Membership only: a collision can suppress an uncertain correction.
def fingerprint(word):
    h=2166136261
    for byte in word.encode("utf8"):
        h=((h^byte)*16777619)&0xffffffff
    return h

def collect(code,alphabet,sha):
    path=source/(code+'.gz')
    with path.open('rb') as f:
        if hashlib.file_digest(f,'sha256').hexdigest()!=sha:
            raise ValueError('Unexpected source version: '+path.name)
    keep=re.compile(alphabet)
    with gzip.open(path,'rt',encoding='utf8') as f:
        for line in f:
            entry=line.strip()
            if keep.fullmatch(entry):
                yield fingerprint(entry.lower())

def build(code,alphabet,sha):
    terms=sorted(set(collect(code,alphabet,sha)))
    print(code,len(terms))
    with (OUT/(code+'_titles.bin')).open('wb') as f:
        for key in terms:
            f.write(struct.pack('<I',key))

build('ru','[а-яёА-ЯЁ]{3,19}','ee873be8cbb89d54c1761925a41c9019233fed685f5d15f9e35df75a26071db7')
