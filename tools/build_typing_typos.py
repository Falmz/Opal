"""Extract unambiguous English typos whose target is present in Opal.
Usage: py tools/build_typing_typos.py PATH_TO_words.csv
See WORDS.md for the pinned source and license.
"""
import collections
from pathlib import Path
import re
import sys

ROOT=Path(__file__).resolve().parents[1]/'crates/core/src/typing'
words=set(line.split()[0] for line in (ROOT/'en.txt').read_text(encoding='utf8').splitlines())
protected=set((ROOT/'community.txt').read_text(encoding='utf8').split())
corrections=collections.defaultdict(list)
for line in Path(sys.argv[1]).read_text(encoding='utf8').splitlines():
    parts=line.split(',')
    if len(parts)!=2:
        continue
    wrong,word=parts
    if word in words and wrong not in words and wrong not in protected and re.fullmatch('[a-z]{4,20}',wrong):
        corrections[word].append(wrong)
with (ROOT/'english_typos.txt').open('w',encoding='utf8',newline='\n') as f:
    for word, variants in sorted(corrections.items()):
        print(word,*variants,file=f)
