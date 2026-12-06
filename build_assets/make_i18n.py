# SPDX-License-Identifier: GPL-3.0-or-later
"""Собрать i18n/<lang>.json из i18n_table.py и проверить, что все русские строки интерфейса покрыты."""
import json
import os
import re
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
from i18n_table import T, LANGS  # noqa: E402

out = os.path.join(os.path.dirname(here), "i18n")
os.makedirs(out, exist_ok=True)
for i, lang in enumerate(LANGS):
    d = {k: v[i] for k, v in T.items()}
    with open(os.path.join(out, f"{lang}.json"), "w", encoding="utf-8") as f:
        json.dump(d, f, ensure_ascii=False, indent=0)

# покрытие: каждый русский фрагмент интерфейса либо есть в таблице, либо собирается из её фрагментов/числительных
frags = json.load(open(os.path.join(here, "strings_ru.json"), encoding="utf-8"))
keys = sorted(T, key=len, reverse=True)
plural = {"минут", "минуту", "минуты", "час", "часа", "часов", "день", "дня", "дней", "месяц", "месяца", "месяцев",
          "год", "года", "лет", "назад"}
missing = []
for f in frags:
    rest = f
    for k in keys:
        rest = rest.replace(k, " ")
    words = [w for w in re.findall(r"[А-Яа-яЁё]+", rest) if w not in plural]
    if words:
        missing.append((f, words))
print(f"{len(T)} keys x {len(LANGS)} languages written to {out}")
print("not covered:", len(missing))
for f, w in missing:
    print("  ", f, "->", w)
