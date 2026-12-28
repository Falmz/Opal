"""Build Opal's offline Russian inflection index, with no benchmark data.

Python 3.10+, pymorphy3==2.0.6, pymorphy3-dicts-ru==2.4.417150.4580142.
Source data: OpenCorpora 0.92 rev. 417150, CC BY-SA 3.0. See typing/WORDS.md.
"""
from pathlib import Path
import re
import pymorphy3

target = Path(__file__).resolve().parents[1] / "crates/core/src/typing"
dictionary = pymorphy3.MorphAnalyzer(lang="ru").dictionary
assert str(dictionary.meta["source_revision"]) == "417150"
classes = {}
gender = {"masc": "m", "femn": "f", "neut": "n"}
cases = dict(zip("nomn gent datv accs ablt loct gen2 loc2".split(), "ngdailgl"))

def symbol(tag):
    if tag.POS == "INFN":
        return "vi"
    if tag.POS == "VERB" and tag.mood == "indc":
        if tag.tense == "past":
            return "v" + ("p" if tag.number == "plur" else gender.get(tag.gender,"x"))
        if tag.person:
            return "v" + str(int(tag.person[0]) + (3 if tag.number == "plur" else 0))
    if tag.POS not in ("ADJF", "NOUN") or tag.case not in cases:
        return None
    kind = "a" if tag.POS == "ADJF" else "s"
    sex = "p" if tag.number == "plur" else gender.get(tag.gender,"x")
    anim = "y" if tag.animacy == "anim" else "o" if tag.animacy == "inan" else "x"
    return kind + sex + cases[tag.case] + anim

for i in range(len(dictionary.paradigms)):
    info=dictionary.build_paradigm_info(i)
    prefix, base, tail=info[0]
    if prefix or base.POS not in ("NOUN","ADJF","INFN") or base.grammemes.intersection({"Abbr","Patr","Surn","Fixd","Init","Orgn","Trad","Erro","Dist","Geox","Arch","Prnt"}):
        continue
    forms=[]
    for pre, tag, suffix in info:
        if pre or tag.grammemes.intersection({"Erro","Dist","Arch","V-oy","V-ie","V-bi","V-sh","Infr"}):
            continue
        code=symbol(tag)
        if code and (code,suffix) not in forms:
            forms.append((code,suffix))
    if len(forms)>1:
        classes[i]=(tail, " ".join(code+":"+s for code,s in forms))

stems=set()
other=set()
keep={i:{k for k,(_,tag,_) in enumerate(dictionary.build_paradigm_info(i)) if tag.POS in {'ADJS','ADVB','PRED','NPRO','COMP','PRCL','CONJ','PREP','NUMR','INTJ'}} for i in range(len(dictionary.paradigms))}
for word,(pid,index) in dictionary.words.iteritems():
    if index in keep[pid] and len(word)<=14 and re.fullmatch("[а-яё]{3,26}",word):
        other.add(word.replace("ё","е"))
    if index or pid not in classes or not re.fullmatch("[а-яё]{2,26}",word):
        continue
    tail, paradigm=classes[pid]
    if not word.endswith(tail):
        continue
    stems.add((word.removesuffix(tail),paradigm))

all_forms=sorted({s for _,s in stems})
by_index={p:i for i,p in enumerate(all_forms)}
with (target/"forms.txt").open("w",encoding="utf8",newline="\n") as f:
    f.write("\n".join(all_forms)+"\n\n")
    for stem,p in sorted(stems):
        f.write(f"{stem} {by_index[p]}\n")
print(len(stems),"stems",len(all_forms),"paradigms")

with (target/'protected.txt').open('w',encoding='utf8',newline='\n') as f:
    f.write('\n'.join(sorted(other))+'\n')
print(len(other),"other spellings, for protection only")
