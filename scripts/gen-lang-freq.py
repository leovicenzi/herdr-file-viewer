"""Regenerates assets/speech-lang-freq.tsv, the word table read-aloud uses to tell English from
Portuguese (src/speech/language.rs). Run with the read-aloud venv, which has wordfreq:

    .venv-tts/bin/python scripts/gen-lang-freq.py

Each line is `word<TAB>en<TAB>pt`: the word's frequency on wordfreq's Zipf scale (log10 of
occurrences per billion words; 0 = unseen) in English and in Portuguese, to one decimal. Only the
most common words of each language are kept, and only words whose two values differ enough to be
evidence, so the table stays small.
"""
import os
import re

from wordfreq import top_n_list, zipf_frequency

TOP = 30000          # most common words taken from each language
MIN_GAP = 0.5        # words used about equally in both are no evidence; leave them out
OUT = os.path.join(os.path.dirname(__file__), "..", "assets", "speech-lang-freq.tsv")

words = set(top_n_list("en", TOP)) | set(top_n_list("pt", TOP))
rows = []
for w in sorted(words):
    if not re.fullmatch(r"[^\W\d_]+(?:'[^\W\d_]+)?", w) or len(w) < 2:
        continue
    en, pt = round(zipf_frequency(w, "en"), 1), round(zipf_frequency(w, "pt"), 1)
    if abs(en - pt) >= MIN_GAP:
        rows.append(f"{w}\t{en}\t{pt}")
with open(OUT, "w", encoding="utf-8") as f:
    f.write("\n".join(rows) + "\n")
print(f"{len(rows)} words -> {os.path.normpath(OUT)}")
