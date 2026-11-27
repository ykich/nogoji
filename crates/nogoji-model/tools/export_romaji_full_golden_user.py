"""全文ローマ字の段階の記録のうち、利用者の語（ユーザー辞書。user_words）の例を作る（export_romaji_full_golden.py が呼ぶ）。

例の文と語は、ここに手で書いたものと、eval/tests の利用者の語の試験（USER_TEST_FILES）の文字列の定数だけ
（データセットの文・romaji_full_cases は使わない）。乱数の例は種を固定している。

書き出す鍵（どれも新しい鍵。今までの鍵の中身は変えない）:
- user_words_parse: 語の表の読み込み（文字列 → 語と飛ばした行。行のリストの読み込みも）。乱数の行も入れて Rust と比べる
- user_runs / user_segment / user_phrase / user_absorb / user_english_word: 並び・分け方・英語の文か・空白・英単語らしいか
  （fixer.with_user_words で作った表を使う。Rust は UserWordTables で同じ表を作る）
- user_fix: 偽のモデルで直す例（spec に "user_words": 語の行のリスト）
"""

import ast
import random
import re

from nogoji_eval import romaji_full_rules as rules
from nogoji_eval import romaji_full_runs as runs
from nogoji_eval.romaji_full_segment import looks_like_english_phrase, segment
from nogoji_eval.user_words import load_user_words, parse_user_words

USER_TEST_FILES = ["test_user_words.py", "test_romaji_full_user_words.py"]
MAX_TEST_STRING_CHARS = 60
USER_SEED = 20261126
RANDOM_PARSE_TEXTS = 400
# 語の組（この記録のために作った語。Zenn・Hono・Kibako は TESTING.md の手の確かめと同じ作り物の名前）
USER_WORD_SETS = [
    ["Zenn", "Hono", "Hono Router", "Tama.js", "Kibako"],
    ["Hi", "Ki", "Mi", "Go", "kanata", "NEXT.js", "Github", "ZENN"],
    ["GIT", "Vue3", "C++", "Hono.js", "Kibako Box", "zenn", "Slack"],
]
# この記録のための文（利用者の語の、当てる・当てない・守る）
USER_TEXTS = [
    "zennnokiji wo kaita", "honokana kaori", "kyou ha hono de tsukuru", "hono router de tsukau",
    "kinou tama.jsde tsukutta", "kibakoni ireta", "Kibakowo akeru", "KIBAKOno naka", "kibako box wo katta",
    "zenn ni kaita", "ZENNnokiji", "honode atarashii apuri", "tsukatta no ha honodesu", "honowotsukau",
    "HONOde tsukau", "Honode tsukau", "kanatanokiji wo yomu", "tama.jsx wo yomu", "Tama.jsnosettei wo kaeru",
    "next.jsde tsukutta", "hitotoshite ikiru", "kinoushita", "mitodoketa hanashi", "gonokoto", "kyou ha go de kaku",
    "git rebase wo shita", "git rebase main", "vue3de tsukuru", "c++kara hajimeta", "hono.jsde kaku",
    "Zenn to Hono wo tsukau", "Zenn to Hono", "npm install hono", "honoを入れた。", "https://hono.dev/docs を見て",
    "src/honodetsukau", "`honowotsukau` wo yomu", "github de zenn no kiji", "githubnozenn", "zenn hono kibako",
    "i use hono every day", "hono router hono router", "kyouha zenn\nashitaha hono", "Zenn de", "zennde",
    "zennnokijiwo kaita", "honorouterde", "kibako box ni ireta", "slackde renraku", "Slack to Zenn",
    "kyouha slack zoomde", "github actions de", "google drive ni hozon", "hono router to google drive",
    "kinou Kibakode", "kibako. hono", "hono, zenn", "zenn-hono", "HiHi", "hi ha", "kinou go de",
]
# 英単語らしいか・表にない英単語かを見る語
USER_ENGLISH_WORDS = ["zenn", "Zenn", "ZENN", "hono", "kibako", "tama.js", "hono router", "go", "hi", "kanata",
                      "github", "slack", "xyz", "kara"]
REPLACEMENTS = ("今日は", "で作った", "Slack", "")


def user_test_strings(eval_dir, has_lone_surrogate):
    """USER_TEST_FILES の、英字を含む短い文字列の定数（出てきた順。同じものは1つ）。"""
    found = []
    for name in USER_TEST_FILES:
        tree = ast.parse((eval_dir / "tests" / name).read_text(encoding="utf-8"))
        for node in ast.walk(tree):
            if isinstance(node, ast.Constant) and isinstance(node.value, str):
                value = node.value
                if 0 < len(value) <= MAX_TEST_STRING_CHARS and "\t" not in value and re.search("[A-Za-z]", value) \
                        and not has_lone_surrogate(value):
                    found.append(value)
    return list(dict.fromkeys(found))


def parse_record(words):
    return {"words": [[key, spelling] for key, spelling in words.words.items()],
            "skipped": [[s.line, s.reason.value] for s in words.skipped]}


PARSE_PIECES = ["\n", "\r", "\r\n", " ", "  ", "\t", "　", "\x1c", "﻿", "#", "Hono", "zenn", "Zenn", "ZENN",
                "Hono Router", ".", "-", "+", "js", "3", "あ", "x" * 70, "de", "kara", "_", "/", "a", "Ki", "naïve"]


def random_parse_text(rng):
    return "".join(rng.choice(PARSE_PIECES) for _ in range(rng.randint(0, 25)))


def parse_cases(test_strings):
    texts = ["", "Zenn\nHono\nHono Router\nHono.js\n", "# my words\n\n   \n  Zenn  \n\t#Hono\nkanata\r\n",
             "﻿Zenn\n", "﻿﻿Zenn\n", "Hono\nHONO\nhono\n", "Hono!\nHono\n", "Zenn\rHono\nKibako\n",
             "Vue3\nC++\nF#\nx.y-z\nhono-\n.hono\n", "no\nWO\nha\nsan\nSama\ndesu\nmade\ne\nka\n",
             "a" * 64 + "\n" + "a" * 65 + "\n", "　Zenn\x1c\n", "Zenn\n" * 3,
             "\n".join(f"word{chr(97 + i % 26)}{i}x" for i in range(2003)), "?\n" * 150]
    rng = random.Random(USER_SEED)
    texts += test_strings + [random_parse_text(rng) for _ in range(RANDOM_PARSE_TEXTS)]
    text_cases = [[text, parse_record(load_user_words(text))] for text in dict.fromkeys(texts)]
    lists = [["Zenn", "Hono Router", "bad entry!"], ["Zenn\nHono"], ["  Zenn ", "#Hono", "", "Kibako"], []]
    list_cases = [[lines, parse_record(parse_user_words(lines))] for lines in lists + USER_WORD_SETS]
    return text_cases, list_cases


def user_fixer(helpers, words, extra=None):
    """同梱の表の fixer に、語の行のリスト words を当てたもの（モデルは使わない部分だけに使う）。"""
    base = helpers.make_fixer(helpers.fixer_spec(table=helpers.BUNDLED, extra=extra))
    return base.with_user_words(parse_user_words(words))


def user_runs_cases(helpers, texts):
    cases, found_runs = [], []
    for text in texts:
        for words in USER_WORD_SETS:
            for english in (None, helpers.FAKE_WORDS):
                fixer = user_fixer(helpers, words)
                spans, respellings = runs.find_run_spans_and_respellings(
                    text, fixer.spellings, helpers.resolve_words(english), user_names=fixer._run_names)
                cases.append({"text": text, "words": words, "english": english, "runs": [list(s) for s in spans],
                              "respellings": sorted([start, s] for start, s in respellings.items())})
                if english is None:
                    found_runs += [(text, start, end, kind, tuple(words)) for start, end, kind in spans]
    return cases, list(dict.fromkeys(found_runs))


def user_segment_cases(helpers, found_runs):
    cases = []
    for run, kind, words in dict.fromkeys((text[a:b], kind, words) for text, a, b, kind, words in found_runs):
        for extra in (None, helpers.FAKE_WORDS):
            fixer = user_fixer(helpers, list(words))
            fold_capital = kind != runs.MULTI_CAPS_KIND
            found = segment(run, fixer._segment_table, extra_word=helpers.resolve_words(extra),
                            fold_capital=fold_capital, forced=fixer._forced)
            cases.append({"run": run, "words": list(words), "extra": extra, "fold_capital": fold_capital,
                          "result": [helpers.seg_record(s) for s in found]})
    return cases


def user_phrase_cases(helpers, found_runs):
    cases = []
    for run, words in dict.fromkeys((text[a:b], words) for text, a, b, _, words in found_runs):
        for extra in (None, helpers.FAKE_WORDS):
            fixer = user_fixer(helpers, list(words))
            found = looks_like_english_phrase(run, fixer._phrase_table, helpers.resolve_words(extra),
                                              names=fixer._phrase_names)
            cases.append([run, list(words), extra, found])
    return cases


def user_absorb_cases(helpers, found_runs):
    cases = []
    for text, start, end, _, words in found_runs:
        fixer = user_fixer(helpers, list(words))
        for replacement in REPLACEMENTS:
            absorb = rules.absorbed_spaces(text, start, end, replacement, fixer._symbol_names)
            cases.append([text, list(words), start, end, replacement, list(absorb)])
    return cases


def user_english_cases(helpers):
    cases = []
    for words in USER_WORD_SETS:
        for extra in (None, helpers.FAKE_WORDS):
            fixer = user_fixer(helpers, words, extra)
            for word in USER_ENGLISH_WORDS:
                cases.append([word, words, extra, fixer.is_english_word(word), fixer.is_known_english(word)])
    return cases


def crosses_line(helpers, text, words):
    """英語の行の守りで、Python が改行の向こうの語を拾う並び（Rust と意図して違う）があるか。"""
    fixer = user_fixer(helpers, words)
    return helpers.has_cross_line_guard(text) or any(
        helpers.guard_crosses_line(text, start, end) for start, end, _ in fixer.find_run_spans(text))


def user_fix_cases(helpers, texts):
    conversions = {"ノキジヲカイタ": "の記事を書いた", "ホノカナカオリ": "ほのかな香り", "キョウハHonoデツクル": "今日はHonoで作る",
                   "キョウハホノデツクル": "今日はほので作る", "デツクル": "で作る", "キノウ": "昨日", "デツクッタ": "で作った",
                   "ニイレタ": "に入れた", "ヲアケル": "を開ける", "ノナカ": "の中", "ヲカッタ": "を買った", "ニカイタ": "に書いた"}
    fake_model = helpers.fixer_spec(False) | {"conversions": conversions}
    plain = helpers.fixer_spec(table=helpers.BUNDLED)
    fake = helpers.fixer_spec(table=helpers.BUNDLED, extra=helpers.FAKE_WORDS, reader={"明日は休み": "アシタハヤスミ"})
    cases = []
    for text in texts:
        for words in USER_WORD_SETS:
            if crosses_line(helpers, text, words):
                continue
            for spec in (fake_model, plain, fake):
                cases.append(helpers.fix_case(spec | {"user_words": words}, text))
    return cases


def user_word_cases(helpers, eval_dir):
    """利用者の語の記録（鍵 → 例の並び）。helpers は export_romaji_full_golden の関数と定数。"""
    test_strings = user_test_strings(eval_dir, rules.has_lone_surrogate)
    spellings = [helpers.SPELLINGS] + [user_fixer(helpers, words).spellings for words in USER_WORD_SETS]
    texts = [t for t in dict.fromkeys(USER_TEXTS + test_strings)
             if not any(helpers.has_spelling_tie(t, s) for s in spellings)]
    text_parse, list_parse = parse_cases(test_strings)
    run_cases, found_runs = user_runs_cases(helpers, texts)
    return {
        "user_words_parse": text_parse,
        "user_words_parse_lines": list_parse,
        "user_runs": run_cases,
        "user_segment": user_segment_cases(helpers, found_runs),
        "user_phrase": user_phrase_cases(helpers, found_runs),
        "user_absorb": user_absorb_cases(helpers, found_runs),
        "user_english_word": user_english_cases(helpers),
        "user_fix": user_fix_cases(helpers, [t for t in dict.fromkeys(USER_TEXTS) if t in texts]),
    }
