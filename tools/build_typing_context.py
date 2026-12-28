"""Create Opal's offline context tables from public word frequencies and sentences.
See crates/core/src/typing/WORDS.md for source versions and attribution.
Usage: py -B tools/build_typing_context.py PATH_TO_DATA
"""
import bz2
import collections
import hashlib
import re
import struct
import sys
from pathlib import Path

SOURCE = Path(sys.argv[1])
DEST = Path(__file__).resolve().parents[1] / 'crates/core/src/typing'
SOURCES = {
    'eng.tsv.bz2': '97eeb4cdb9ea60c4c90501fbf50b39896e2effa99bf44690da876e5b74f83ebf',
    'rus.tsv.bz2': '9cc6f191921d070eabb2b8d3f72d34bee9f20d7a63652c60d37597c83dad376b',
    'ru_full.txt': '32dfd94138aea2667ec455dcc8512029e39bd4b8ea70b09410d569b69d511a30',
    'en_full.txt': '7fea67ab954e2c01df6c608c9826e594cf36f8823b3243554f88245fb75dc506',
}

for name, expected in SOURCES.items():
    with (SOURCE/name).open('rb') as f:
        if hashlib.file_digest(f,'sha256').hexdigest() != expected:
            raise ValueError('Unexpected source version: ' + name)


def compact(key, count, previous):
    number = ((key-previous)<<1) | int(count > 1)
    result = bytearray()
    while number >= 128:
        result.append((number&127)|128)
        number >>= 7
    result.append(number)
    if count > 1:
        if count < 128:
            result.append(count)
        else:
            result.append(128)
            result.extend(struct.pack('<H',min(65535,count)))
    return result

def build(lang):
    # Use integer IDs during counting. Each context is one previous word or a pair.
    pattern = re.compile('[а-яё]{1,25}' if lang=='rus' else '[a-z]{1,25}')
    counts = collections.Counter()
    ranks = {}
    with (SOURCE/(lang[:2]+'_full.txt')).open(encoding='utf8') as f:
        for rank, line in enumerate(f):
            if rank>=300000:
                break
            w=line.strip().split(' ')[0]
            if pattern.fullmatch(w):
                ranks[w]=rank+1
    corpus = SOURCE/(lang+'.tsv.bz2')
    def sentences():
        with bz2.open(corpus,'rt',encoding='utf8') as f:
            for line in f:
                yield pattern.findall(line.split('\t',2)[2].lower())
    for sentence in sentences():
        counts.update(sentence)
    vocab = sorted({w for w,n in ranks.items() if n<=115000 or counts[w]>=2} | {w for w,n in counts.items() if n>=4})
    # The two languages have separate tables, indexed from one.
    ids={w:i+1 for i,w in enumerate(vocab)}
    assert len(ids)<2**20
    with (DEST/(lang[:2]+'_context.txt')).open('w',encoding='utf8',newline='\n') as f:
        for w in vocab:
            print(w, ranks.get(w,0), counts[w], file=f)
    pairs=collections.Counter()
    triples=collections.Counter()
    for sentence in sentences():
        a=b=0
        for w in sentence:
            c=ids.get(w,0)
            if b and c:
                pairs[(b<<20)|c]+=1
                if a:
                    triples[(a<<40)|(b<<20)|c]+=1
            a,b=b,c
    with (DEST/(lang[:2]+'_context.bin')).open('wb') as f:
        last=0
        for grams,limit in [(pairs,1),(triples,3)]:
            for key in sorted(k for k,v in grams.items() if v>=limit):
                f.write(compact(key,grams[key],last))
                last=key
    print(lang,len(vocab),len(pairs),len(triples),flush=True)


for language in ('rus','eng'):
    build(language)
