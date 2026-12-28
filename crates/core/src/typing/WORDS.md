# Opal Typing dictionaries / Словари Opal Typing

## OpenCorpora

[OpenCorpora](https://opencorpora.org/) contributors, Russian morphological dictionary 0.92, revision 417150. Distributed via [pymorphy3-dicts-ru 2.4.417150.4580142](https://pypi.org/project/pymorphy3-dicts-ru/) and read at build time by [pymorphy3](https://github.com/no-plagiarism/pymorphy3). The source dictionary and the two adapted data files are licensed under [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/).

- [forms.txt](forms.txt) contains selected declension and conjugation patterns, then stems with pattern numbers. It omits abbreviations, invariant classes, selected proper names and obsolete variants.
- [protected.txt](protected.txt) contains additional spellings, with ё folded to е, to reduce false spelling changes. These include adverbs, short adjectives, pronouns and particles.
- [Regeneration script](../../../../tools/build_typing_forms.py). Python and the source dictionary are only needed to regenerate these data files.

Авторы словаря — участники проекта OpenCorpora. Из редакции 417150 взяты основы и схемы склонения и спряжения. Дополнительный список слов уменьшает число ошибочных замен. Исходный словарь и обе переработанные подборки распространяются по CC BY-SA 3.0. Пользователю не нужно устанавливать Python или скачивать словари.

## FrequencyWords

[Hermit Dave, FrequencyWords 2018](https://github.com/hermitdave/FrequencyWords/tree/525f9b560de45753a5ea01069454e72e9aa541c6) based on OpenSubtitles via [OPUS](https://opus.nlpl.eu/OpenSubtitles/). Source data and adaptations are licensed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).

- [Russian source](https://github.com/hermitdave/FrequencyWords/blob/525f9b560de45753a5ea01069454e72e9aa541c6/content/2018/ru/ru_50k.txt) → [ru.txt](ru.txt), 48,249 entries.
- [English source](https://github.com/hermitdave/FrequencyWords/blob/525f9b560de45753a5ea01069454e72e9aa541c6/content/2018/en/en_50k.txt) → [en.txt](en.txt), 46,717 entries.

Only single lowercase words of 1–28 letters in the respective alphabet are kept, in source order with their original counts. The Opal Typing implementation, supplementary vocabulary and phrase rules remain part of Opal under GPL-3.0.

Русская и английская подборки FrequencyWords от Hermit Dave основаны на OpenSubtitles. Оставлены отдельные слова из строчных букв соответствующего алфавита длиной от 1 до 28 букв. Порядок и частоты сохранены. Исходные списки и эти подборки распространяются по CC BY-SA 4.0.
