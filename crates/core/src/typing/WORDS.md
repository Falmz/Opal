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

## Completion confidence / Точность подсказок

The [model generator](../../../../tools/build_typing_precision.py) and [Rust feature exporter](../../../../tools/typing_rows.rs) reuse the context, written and inflection data credited here (Tatoeba, FrequencyWords, Wikipedia and OpenCorpora). The additional training data comes from the following [Universal Dependencies](https://universaldependencies.org/) contributors and treebanks. Download the training files as indicated before running the generator. The script verifies the SHA-256 digest of each input.

- [UD Russian GSD contributors](https://universaldependencies.org/treebanks/ru_gsd/), [r2.16 training file](https://raw.githubusercontent.com/UniversalDependencies/UD_Russian-GSD/r2.16/ru_gsd-ud-train.conllu) → `ru.train`.
- [UD English EWT contributors](https://universaldependencies.org/treebanks/en_ewt/), [training file at c5baffd](https://raw.githubusercontent.com/UniversalDependencies/UD_English-EWT/c5baffde1e106bcd828c520109eb905bfc3ac06f/en_ewt-ud-train.conllu) → `en.train`.
- [UD Russian Taiga contributors](https://universaldependencies.org/treebanks/ru_taiga/), [r2.16 training parts a–e](https://github.com/UniversalDependencies/UD_Russian-Taiga/tree/r2.16) → save each `ru_taiga-ud-train-X.conllu` as `taigaX.train`, where X is a, b, c, d or e.

The three UD sources and the adapted data files are available under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The generator builds context vectors (`*.vec`), word classes and transition statistics (`*.pos`), usage weights (`*.weights`) and decision trees (`rank.bin`). Only the weights use Taiga. The trees learn from prefixes in GSD and EWT training sentences. The code and the original [conversation cues](conversation.txt) are part of Opal under GPL-3.0.

Подсказки рассчитываются локально. Для генерации модели использованы открытые учебные разделы Universal Dependencies и перечисленные здесь словари Opal. Из частот слов и сочетаний получены векторы контекста и таблицы переходов между группами слов. Для обучения деревьев решений использованы русские примеры из GSD и английские из EWT. Корпус Taiga участвует только в расчёте весов слов. Производные файлы модели доступны по CC BY-SA 4.0. Разговорные сочетания и код распространяются вместе с Opal по GPL-3.0.


### Short prefixes / Короткие начала слов

The [calibration script](../../../../tools/build_completion_priors.py) builds `ru_completion.bin` and `en_completion.bin` from the weights above, the annotated Russian training files, Tatoeba sentence positions and corrected Russian text. Use Python 3.11 or later. Run `python tools/build_completion_priors.py TRAINING_DIRECTORY` after generating the weights. Keep the Russian UD training files in that directory and add these inputs. The script pins each export by SHA-256.

- Tatoeba contributors, [Russian](https://downloads.tatoeba.org/exports/per_language/rus/rus_sentences.tsv.bz2) → `rus.bz2` and [English](https://downloads.tatoeba.org/exports/per_language/eng/eng_sentences.tsv.bz2) → `eng.bz2`, [CC BY 2.0 FR](https://creativecommons.org/licenses/by/2.0/fr/).
- [ai-forever and contributors, spellcheck_punctuation_benchmark](https://huggingface.co/datasets/ai-forever/spellcheck_punctuation_benchmark), MIT license (notice below). [MultidomainGold train](https://huggingface.co/datasets/ai-forever/spellcheck_punctuation_benchmark/resolve/efa1663eade2afd35c8569fb149f94751c3cbfc0/data/MultidomainGold/train.json) → `MultidomainGoldtrain.json` and [RUSpellRU train](https://huggingface.co/datasets/ai-forever/spellcheck_punctuation_benchmark/resolve/efa1663eade2afd35c8569fb149f94751c3cbfc0/data/RUSpellRU/train.json) → `RUSpellRUtrain.json`.

Only the corrected training sentences contribute word counts. The two derived tables contain numerical weights and are shared under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).

Для коротких начал слов Opal учитывает, как часто слово встречается в начале и внутри предложения. Для русского языка дополнительно учтены частоты в исправленных текстах из учебных разделов MultidomainGold и RUSpellRU. Генератор проверяет контрольные суммы исходных файлов. В таблицы входят только числовые веса. При вводе всё вычисляется на устройстве.

## Word completion / Подсказки целых слов

[collocations.txt](collocations.txt) lists original English and Russian word combinations for Opal under GPL-3.0. Each line maps one or two preceding words to possible next words. The engine filters these options by the typed letters. This list is independent of the personal dictionary and does not store user input.

В [collocations.txt](collocations.txt) собраны русские и английские словосочетания, составленные для Opal. Перед вертикальной чертой записано одно или два слова, за ней — возможные продолжения. Программа учитывает только те варианты, которые начинаются с уже введённых букв.

## Russian completion model / Модель подсказок для русского языка

[ru_network.bin](ru_network.bin) contains information from [FineWeb2](https://huggingface.co/datasets/HuggingFaceFW/fineweb-2) by Guilherme Penedo and colleagues, available under the [ODC Attribution License 1.0](https://opendatacommons.org/licenses/by/1-0/). The model learns to choose between words with the same first two or three letters using up to four preceding words. Only raw corpus text and the [Opal vocabulary](ru_context.txt) are used for training. Evaluation answers and user input are excluded.

Download the [first Russian shard](https://huggingface.co/datasets/HuggingFaceFW/fineweb-2/resolve/af9c13333eb981300149d5ca60a8e9d659b276b9/data/rus_Cyrl/train/000_00000.parquet). From the repository root, run the [generator](../../../../tools/build_typing_network.py) with Rust, Python and DuckDB 2.0.1 installed.

```sh
python -B tools/build_typing_network.py /path/to/000_00000.parquet
```

DuckDB reads the first 630,000 rows on one thread in batches of 5,000. The generator fetches 250 rows at a time and sends each UTF-8 text followed by a newline to the [extractor](../../../../tools/extract_typing_network.rs). The [trainer](../../../../tools/train_typing_network.rs) reads the resulting word IDs from `words.dat`. The generator compiles both tools with `rustc --edition=2021 -O -C target-cpu=native -C codegen-units=1` and saves the fourth checkpoint (`large4.bin`) as `ru_network.bin`.

Модель выбирает слово по двум или трём первым буквам и учитывает до четырёх предыдущих слов. Для обучения использованы словарь Opal и первые 630 000 записей из первого русского файла FineWeb2 (ODC-BY 1.0). Ответы проверочных заданий и ввод пользователей в обучение не входят.

Чтобы повторить обучение, скачайте русский файл по ссылке выше, установите Rust, Python и DuckDB 2.0.1 и выполните команду из корня проекта. Генератор в один поток читает по 5 000 записей, передаёт тексты в UTF-8 по 250 записей и разделяет их переводом строки. Извлечённые номера слов попадают в `words.dat`. После четырёх проходов обучения генератор сохраняет веса из `large4.bin` в `ru_network.bin`. Эти инструменты нужны только для обучения.

## Written language / Письменная речь

[Wikipedia](https://huggingface.co/datasets/wikimedia/wikipedia), 1 November 2023 snapshot, by Wikipedia contributors, via Wikimedia. Source material used under [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/).

- [Russian Wikipedia](https://ru.wikipedia.org/) · [source shard](https://huggingface.co/datasets/wikimedia/wikipedia/resolve/main/20231101.ru/train-00007-of-00021.parquet) → [ru_written.bin](ru_written.bin).
- [English Wikipedia](https://en.wikipedia.org/) · [source shard](https://huggingface.co/datasets/wikimedia/wikipedia/resolve/main/20231101.en/train-00007-of-00041.parquet) → [en_written.bin](en_written.bin).

[Build script and checksums](../../../../tools/build_typing_written.py) · [word pair counter](../../../../tools/count_written.rs). The script lowercases alphabetic tokens, uses the vocabulary IDs of the corresponding context table, counts adjacent pairs within paragraphs and drops pairs seen just once. Counts saturate at 16,383. The adapted tables are available under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Regenerate them when changing the vocabulary or word order of the corresponding context table.

Участники русской и английской Википедии предоставили исходные тексты на условиях CC BY-SA 3.0. Из двух файлов снимка от 1 ноября 2023 года получены частоты слов и соседних пар. Одиночные сочетания отфильтрованы. Полученные таблицы распространяются по CC BY-SA 4.0. В них нет статей целиком или личных сообщений пользователей.

## Context and usage / Контекст и частоты

Opal builds its local word and phrase statistics using independent public sources. The 0.7.7 tables do not contain personal typing logs or the Axel Keys model. External evaluation data is kept separate from dictionary generation.

- [Tatoeba](https://tatoeba.org/en/downloads), contributors to the English and Russian sentence collections, [CC BY 2.0 FR](https://creativecommons.org/licenses/by/2.0/fr/). [Russian export](https://downloads.tatoeba.org/exports/per_language/rus/rus_sentences.tsv.bz2), [English export](https://downloads.tatoeba.org/exports/per_language/eng/eng_sentences.tsv.bz2), 2026-12-26 snapshots. Tatoeba sentences were tokenised and reduced to word and adjacent pair/triple counts. No complete sentences are stored by the model.
- FrequencyWords (credited above), [Russian full](https://github.com/hermitdave/FrequencyWords/blob/525f9b560de45753a5ea01069454e72e9aa541c6/content/2018/ru/ru_full.txt) and [English full](https://github.com/hermitdave/FrequencyWords/blob/525f9b560de45753a5ea01069454e72e9aa541c6/content/2018/en/en_full.txt). The adapted vocabulary, rank and context files `{ru,en}_context.{txt,bin}` are distributed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). [Generator and source checksums](../../../../tools/build_typing_context.py).
- [wordfreq 3.1.1](https://pypi.org/project/wordfreq/3.1.1/) by Robyn Speer and contributors. [Data sources and credits](https://github.com/rspeer/wordfreq#license). [Usage table generator](../../../../tools/build_typing_usage.py) converts the Russian and English lists to 48-bit fingerprints and frequency bins. The derived data in `usage.bin` is under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Sources include the Leeds Internet Corpus, Wikipedia, ParaCrawl, OPUS OpenSubtitles 2018 (OpenSubtitles), and the freely available [SUBTLEX](https://crr.ugent.be/programs-data/subtitle-frequencies) word lists by Marc Brysbaert and collaborators.

Для подбора продолжения используются частоты слов и сочетаний из русской и английской коллекций Tatoeba и списков FrequencyWords. Таблица wordfreq помогает отличать опечатки от редких слов. Модель встроена в программу и работает без доступа к сети. Повторное создание таблиц требует исходных файлов указанных версий. Наборы для оценки качества не участвуют в создании этих таблиц.

### Spelling data / Орфография

- [Russian Wiktionary contributors](https://ru.wiktionary.org/), [2026-12 title export](https://dumps.wikimedia.org/ruwiktionary/20261201/), [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The adapted `ru_titles.bin` is a membership index of single-word titles in Cyrillic, converted to lowercase and stored as fingerprints. [Generator](../../../../tools/build_typing_titles.py).
- [Typos contributors, English dictionary](https://github.com/crate-ci/typos/blob/b41eb62e9a8096c9ba6636e2365d3f56018a203c/crates/typos-dict/assets/words.csv). [Generator](../../../../tools/build_typing_typos.py) filters the dictionary to unambiguous alphabetic corrections and groups variants by headword in `english_typos.txt`. Distributed under the MIT license below.
- The supplementary spelling and community lists are original additions to Opal. No exam items or evaluation scripts are loaded by the app.

Указатель заголовков русского Викисловаря защищает редкие слова. Из базы Typos отобраны английские опечатки с одним вариантом замены. Списки дополнены лексикой из разных областей, включая программирование и игры.

#### Typos and ai-forever spellcheck_punctuation_benchmark · MIT

Copyright (c) Individual contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
