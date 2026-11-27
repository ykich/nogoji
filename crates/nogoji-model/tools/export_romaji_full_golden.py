"""全文ローマ字の段階（romaji_full）の、Python の参照実装の記録を書き出す。Rust の試験（tests/romaji_full_golden.rs）が読む。

使い方（eval/ で。モデルも Sudachi も使わない。偽のモデルは記録の中の仕様から作る）:
    uv run python ../crates/nogoji-model/tools/export_romaji_full_golden.py

参照の実装は eval/nogoji_eval/romaji_full*.py と english_words.py（作業ツリーの版）。どの版で書き出したかは、
記録の "sources"（ファイルごとの sha256）に残す。

書き出すもの: crates/nogoji-model/tests/fixtures/romaji_full_golden.json
例の文は eval/tests/test_romaji_full*.py の入力（TEST_FILES の文字列の定数を含む）と、この記録のために作ったもの
（データセットの文は使わない）。乱数の例は種を固定している。
"""

import ast
import hashlib
import json
import os
import random
import re
import sys
from pathlib import Path

REPO_DIR = Path(__file__).resolve().parents[3]
EVAL_DIR = Path(os.environ.get("NOGOJI_EVAL_DIR", str(REPO_DIR / "eval")))
sys.path.insert(0, str(EVAL_DIR))

from nogoji_eval import romaji_full_guess as guess  # noqa: E402
from nogoji_eval import romaji_full_rules as rules  # noqa: E402
from nogoji_eval import romaji_full_runs as runs  # noqa: E402
from nogoji_eval import romaji_full_segment as seg_module  # noqa: E402
from nogoji_eval.english_words import COMMAND_WORDS, MULTI_WORD_NAMES, SYMBOL_NAMES, TOOL_NAMES, load_table  # noqa: E402
from nogoji_eval.romaji_full import RomajiFullFixer  # noqa: E402
from nogoji_eval.romaji_full_eval import materialize  # noqa: E402
from nogoji_eval.romaji_full_kana import romaji_edges, romaji_readings  # noqa: E402
from nogoji_eval.romaji_full_runs import find_runs, has_glued_romaji_tail, sentence_dots  # noqa: E402
from nogoji_eval.romaji_full_segment import looks_like_command_line, looks_like_english_phrase, segment  # noqa: E402
from nogoji_eval.romaji_full_runs import MIN_SPELLING_CHARS, TOKEN_PATTERN  # noqa: E402
from nogoji_eval.user_words import parse_user_words  # noqa: E402
from export_romaji_full_golden_user import user_word_cases  # noqa: E402

OUT_PATH = REPO_DIR / "crates" / "nogoji-model" / "tests" / "fixtures" / "romaji_full_golden.json"
SOURCE_FILES = ["romaji_full.py", "romaji_full_runs.py", "romaji_full_segment.py", "romaji_full_guess.py",
                "romaji_full_rules.py", "romaji_full_kana.py", "romaji_full_eval.py", "english_words.py",
                "english_words.tsv", "kana_romaji.py", "zenz_text.py", "user_words.py", "romaji_full_tails.py",
                "romaji_full_name_split.py", "romaji_full_splits.py"]
# 入力の文字列の定数を集める eval/tests のファイル（データセットの文は入っていない、手書きの例）
TEST_FILES = ["test_romaji_full.py", "test_romaji_full_segment.py", "test_romaji_full_multi_caps.py",
              "test_romaji_full_names.py", "test_romaji_full_symbols.py", "test_romaji_full_gaps.py"]
MAX_TEST_STRING_CHARS = 60
# 英単語かを見る関数の代わり（eval/tests の FAKE_ENGLISH と、分け方の試験の extra_word を合わせたもの）
FAKE_ENGLISH = sorted(set(
    "delegate gate kitchen noun mode note debug photo artisan nominate "
    "drive visual studio code actions deploy home music services cloud teams store open use every day "
    "down share work bought yesterday the desktop push "
    "component module token open daily notation tation tokenize derive nodemon demon monorepo note generate "
    "run build made llama send docker commit merge pull returns render "
    # 2026-11-26（eval/tests/test_romaji_full_gaps.py の FAKE_ENGLISH と、ふつうの語の組の語）
    "promise point master man alpha code mode side photo artisan delegate kitchen pro proni michi acrobat air "
    "component boot eleven cola teams slack claude techno tech string number object json response model view "
    "text speech peer head celsius fahrenheit pixel rem welcome japan back basics plan".split()))
# 記録の中で english_word の代わりを指す名前
FAKE_WORDS = "@fake"
SEED = 20261125
RANDOM_READINGS = 300
RANDOM_RUNS = 120
RANDOM_TEXTS = 250
TABLE = load_table()
SPELLINGS = frozenset(TABLE.values())
TEST_SPELLINGS = frozenset({"GitHub", "iPhone", "Slack", "macOS", "Go", "Mac", "iOS"})
# 記録の中で同梱の表（english_words.tsv）を指す名前
BUNDLED = "@bundled"
SEGMENT_TABLE = {"github": "GitHub", "issue": "issue", "api": "API", "note": "note", "slack": "Slack"}

# --- 偽のモデル（仕様は記録に入れ、Rust も同じ仕様から作る） -----------------------------------------

LATIN, KATAKANA, OTHER = "latin", "katakana", "other"
FAKE = {LATIN: 3.0, OTHER: 1.0}
LATIN_FRIENDLY = {LATIN: 0.5, OTHER: 1.0}
KANA_PENALTY = {LATIN: 3.0, KATAKANA: 2.0, OTHER: 1.0}
BASE_CONVERSIONS = {"アシタハヤスミ": "明日は休み", "ゴ": "後"}


class SpecModel:
    """greedy は読みを conversions で引く（なければ読みのまま）。採点は字ごとの重みの和の符号を変えたもの。"""

    def __init__(self, conversions, weights):
        self.conversions = conversions
        self.weights = weights

    def greedy(self, prompt, max_new_tokens):
        reading = prompt.split("\uee00")[1].rstrip("\uee01")
        return self.conversions.get(reading, reading)

    def _weight(self, ch):
        if ch.isascii() and ch.isalpha():
            return self.weights[LATIN]
        if KATAKANA in self.weights and "ァ" <= ch <= "ヺ":
            return self.weights[KATAKANA]
        return self.weights[OTHER]

    def score_outputs(self, prompt, outputs):
        return [-sum(self._weight(ch) for ch in out) for out in outputs]


def resolve_table(table):
    return TABLE if table == BUNDLED else table


def resolve_words(words):
    """記録の英単語の並び（FAKE_WORDS なら FAKE_ENGLISH）を、引く関数にする。None なら None。"""
    if words is None:
        return None
    return frozenset(FAKE_ENGLISH if words == FAKE_WORDS else words).__contains__


def make_fixer(spec):
    """spec の "user_words"（語の行のリスト。利用者の語の例だけにある）があれば、その語を当てた fixer。"""
    reader = spec.get("reader")
    fixer = RomajiFullFixer(
        model=SpecModel(spec["conversions"], spec["weights"]), table=resolve_table(spec["table"]),
        extra_word=resolve_words(spec.get("extra")),
        reader=None if reader is None else (lambda text: reader.get(text, text)),
    )
    if spec.get("user_words"):
        fixer = fixer.with_user_words(parse_user_words(spec["user_words"]))
    return fixer


def fixer_spec(conversions=None, weights=FAKE, table=None, extra=None, reader=None):
    return {"conversions": {**BASE_CONVERSIONS, **(conversions or {})} if conversions is not False else {},
            "weights": weights, "table": table if table is not None else {}, "extra": extra, "reader": reader}


def without_latency(records):
    return [{k: v for k, v in r.items() if k != "latency_ms"} for r in records]


def fix_case(spec, source, threshold=4.0):
    if has_cross_line_guard(source):
        raise ValueError(f"改行をまたぐ守りの並びがある（Rust と意図して違う）: {source!r}")
    output, records = make_fixer(spec).fix(source, threshold=threshold)
    return {"spec": spec, "source": source, "threshold": threshold, "output": output,
            "records": without_latency(records)}


def thresholds_to_check(records):
    margins = sorted(r["margin"] for r in records if r.get("margin") is not None)
    if not margins:
        return [4.0]
    points = [margins[0] - 1, margins[-1] + 1] + [(a + b) / 2 for a, b in zip(margins, margins[1:])]
    return sorted(set(points + [16.0, 20.0]))


def fix_cases_at_all_thresholds(spec, source):
    _, records = make_fixer(spec).fix(source, threshold=4.0)
    return [fix_case(spec, source, t) for t in thresholds_to_check(records)]


# --- 入力（eval/tests の入力と、この記録のための文） ---------------------------------------------

TEST_TEXTS = [
    "ashitahayasumi", "GitHub think", "goで", "ashitahayasumi 。", "memoを", "githubを開いて", "githubni",
    "ashitaha GitHub yasumi", "think", "github", "i am so", "kakunin", "kakuninButton", "kakunin.",
    "Slack kyouha test deploy", "hai, ashitahayasumi.", "e.g. v1.2 3.14 Node.js", "ashitahayasumi...",
    "ashitahayasumi?", "think, ok.", "ashitahayasumi.example.com", "hai,ashitahayasumi.",
    "wakarimashita.sonohoukoude.", "kyouha slack, tabemasu", "tabemasu 3, kimasu", "tabemasu , nomimasu",
    "kyouha, ashita", "kyouha,ashita,asatte", "vercelnoseteiwokaeta", "Vercelnoseteiwokaeta",
    "hononoapiwotsukutta", "Tokyo to Osaka", "Hi, Tanaka san. Ohayou.", "Mr. Tanaka and Ms. Saito",
    "Slack to Zoom wo tsukau", "kyouha Slack to Zoom wo tsukau", "Tokyo to Osaka にiku", "Tokyo kara Osaka",
    "Tokyo to", "Tokyo to Osaka\nSlack to Zoom wo tsukau", "ashitahayasumidesu", "それはkyounoyoteiです",
    "GitHubnoissue", "kyouha GitHub", "UInomongonwokaeta", "iPhonede miruto", "GitHubnoPRwomiru", "Tanakasanni",
    "JavaScriptde", "kaigishitsuBha", "12,800enninarimasu", "v2no", "maitsuki1nichidesu", "UI+no", "main.rsを開く",
    "user_idを変える", "ls -la", "me-ruwookuru", "kin'en", "ashita ha yasumi desu", "https://example.com/abc",
    "`npm run dev`", "kyouhagithubnomimasu", "issuewomiru", "ashita ha yasumi", "kyouhadockerwotsukau", "kokomade",
    "yasumi", "i made a demo site", "thanks for the update", "kyou no kaigi made", "github no issue wo miru",
    "note ni", "noteni", "Gotandade", "iOSde", "iMac", "Macbookde", "sha256", "base64", "node18", "i18n", "e2e",
    "15jikara", "800enni", "naïveな考え", "señorです", "ohayougozaimasu", "noaisatsu", "kakuninsitekudasai",
    "kotodatakara", "gozaimasu", "arigatou gozaimasu", "aimasu ai", "kyouha slack zoomde tsukau",
    "kyouha test deploy shita", "llama-serverwokidou", "me-ru", "kyouha slack zoomde", "toJSON()", "doCSS",
    "getUser", "isEmpty", "onClick", "UIno", "raishuunoMTGha", "kongetsunoKPI", "sakihodonoGitHubni", "e.g.",
    "Node.js", "ohiruhasakiniittekimasune.modoriha13jigorodesu.", "wakarimashita.sonohoukoudesusumemasu",
    "example.com", "index.html", "main.rs", "readme.md", "kakunin.txt", "sakura.io",
    "https://example.com/oshirase.kaisetsu", "yamada.hanako@example.com", "kakunin.oshirase/kaisetsu",
    "yamada.shoten.com", "hanako.tanaka.jp", "kakunin.sagyou:8080", "hai.wakarimashita", "wakarimashita.think",
    "Supabasenodbwotsukau", "Supabasenoseteiwo", "kyouhaplausiblenogamenwomita", "resendnoapiwo",
    "Open README.md and Makefile", "See https://example.com/oshirase", "Saito wo", "Nihongo",
    "Please review the branch and merge it.", "Ashitahayasumidesu", "Saitowo", "Desktop", "Another", "Wonder",
    "Panasonic", "Hirano", "kyouhavercelnodbwotsukau", "vercel db wo tsukau", "dbnodbnodbnodbnodbnodb",
    "vercelnodbwonextjsnoprismawotsukau", "wakarimashitaw", "deshitaw", "desuw", "ohayouw", "wakarimashitawww",
    "deshitawww", "kyouha Slack ni", "a  bc", "shousaiha https://example.jp に", "toiawaseha a@example.com made",
    "Slack zoomde renraku", "- ashita", "# midashi", "1. ashita", "> inyou", "- [ ] kyouha", "- [x] kyouha",
    "はい。 ashita", "はい\n ashita", "dai1,200", "dai1,kimasu", "kyouha slack, x", "tabemasu.x",
    # この記録のための文
    "kyouha\nashitaha yasumi", "Tokyo\nto Osaka", "  ashita  ", "kyou ha, ashita.", "1) kyouha", "* ashita", "＃ ashita",
    "ｋｙｏｕｈａ", "kyouha１２３", "kyouhaＡＢＣ", "honnn", "konnichiha", "onnaonnaonnaonnaonna", "xtultu",
    "naa-n", "n'a", "kan'i", "tt", "nn", "a", "Ka", "KA", "kA", "ashita.\nkyou.", "tabemasu,,nomimasu",
    "ashita, 1,000", "1,ashita", "kyou...ashita", "ashita.Slack", "ashitaha 3.14 desu", "mail: a@b.jp ni",
    "C:\\Users\\yamada ni", "١. ashita", "²) ashita", "kimasu,②", "kimasu,٣ x", "dai²,kimasu", "~/kakunin ni", "#kakunin wo", "@yamada san", "100% kakunin", "a=b ni",
]
SYLLABLES = ("ka ki ku ke ko sa shi su se so ta chi tsu te to na ni nu ne no ha hi fu he ho ma mi mu me mo ya yu "
             "yo ra ri ru re ro wa wo n ga gi gu ge go za ji zu ze zo da de do ba bi bu be bo pa pi pu pe po kya "
             "kyu kyo sha shu sho cha chu cho a i u e o tt kk ss pp nn - n' xtu").split()
EXTRA_PIECES = ["github", "api", "slack", "vercel", "db", "w", "ww", "l", "r", "x", "q", "c", "v", "th", "Ve", "Su",
                " ", " ", "no", "de", "wo", "ha", "san"]
TEXT_PIECES = ["今日は", "。", "、", "です", " ", " ", "  ", "\n", ",", ".", "...", "?", "1", "12", "3.14", "GitHub",
               "API", "Slack", "iPhone", "URL", "https://example.com/a", "`code`", "- ", "# ", "a@b.jp", "e.g.",
               "(", ")", "Tokyo", "to", "Osaka", "MTG", "x2", "v1.2"]


def random_romaji(rng, extra=True):
    pieces = []
    for _ in range(rng.randint(1, 9)):
        pieces.append(rng.choice(EXTRA_PIECES) if extra and rng.random() < 0.25 else rng.choice(SYLLABLES))
    text = "".join(pieces).strip().replace("  ", " ")
    return text or "ka"


def random_text(rng):
    pieces = []
    for _ in range(rng.randint(1, 7)):
        pieces.append(rng.choice(TEXT_PIECES) if rng.random() < 0.45 else random_romaji(rng))
    return "".join(pieces)


def has_spelling_tie(text, spellings):
    """_english_at の最長の一致が2つ以上ある（frozenset の順で結果が変わる）文か。"""
    for match in TOKEN_PATTERN.finditer(text):
        token = match.group()
        for position, ch in enumerate(token):
            if not ch.isupper():
                continue
            matches = {(start, start + len(word)) for word in spellings if len(word) >= MIN_SPELLING_CHARS
                       for start in range(max(0, position - len(word) + 1), position + 1)
                       if token.startswith(word, start)}
            longest = max((b - a for a, b in matches), default=0)
            if sum(1 for a, b in matches if b - a == longest) > 1:
                return True
    return False


def guard_crosses_line(text, start, end):
    """英語の行の守りで、Python が左の語を改行の向こうから拾う並びか（Rust は拾わない。意図した違い）。

    neighbour_words の左の探索は "\n" で止まるが、その後の re.search(...$) の `$` が末尾の改行の前にも合う。
    """
    run = text[start:end]
    if len(run) > rules.MAX_SHORT_RUN_CHARS or not (run.isascii() and run.isalpha() and run.islower()):
        return False
    left = start
    while left > 0 and text[left - 1] in rules.NEIGHBOUR_SKIP:
        left -= 1
    return left > 1 and text[left - 1] == "\n" and rules.NEIGHBOUR_WORD.fullmatch(text[left - 2]) is not None


def has_cross_line_guard(text):
    return any(guard_crosses_line(text, start, end) for start, end in find_runs(text, SPELLINGS))


# --- 記録 ---------------------------------------------------------------------------------------


def seg_record(seg):
    return {"reading": seg.reading(), "cost": seg.cost, "table": seg.converted_table_words,
            "pieces": [[p.start, p.end, p.output, p.english, p.mark, p.name] for p in seg.pieces]}


def segment_case(run, table, extra=None, fold_capital=True):
    found = segment(run, resolve_table(table), extra_word=resolve_words(extra), fold_capital=fold_capital)
    return {"run": run, "table": table, "extra": extra, "fold_capital": fold_capital,
            "result": [seg_record(s) for s in found]}


def guess_case(run):
    return {"run": run, "dead": guess.dead_positions(run),
            "guess": [[a, b, c] for (a, b), c in guess.guess_spans(run).items()],
            "head": [[a, b, c] for (a, b), c in guess.head_spans(run).items()],
            "laugh": [[a, b, c] for (a, b), c in guess.laugh_spans(run).items()]}


def rule_cases(texts):
    """文の中の並びごとに、空白と句読点の規則を、いくつかの置き換えで記録する。"""
    absorb, after, before = [], [], []
    for text in texts:
        for start, end in find_runs(text, SPELLINGS):
            for replacement in ("今日は", "Slack", "あ", "1", "第1", "第②", "第٣", "²", ""):
                left, right = rules.absorbed_spaces(text, start, end, replacement)
                absorb.append([text, start, end, replacement, [left, right]])
                for absorbed in sorted({0, right}):
                    for dot in (False, True):
                        after.append([text, end, replacement, absorbed, dot,
                                      rules.punctuation_after(text, end, replacement, absorbed, sentence_dot=dot)])
                for absorbed in sorted({0, left}):
                    before.append([text, start, replacement, absorbed,
                                   rules.punctuation_before(text, start, replacement, absorbed)])
    return absorb, after, before


def guard_cases(texts):
    fixer = make_fixer(fixer_spec(table={"slack": "Slack", "zoom": "Zoom"}, extra=["osaka", "zoom", "merge"]))
    cases = []
    for text in texts:
        for start, end in find_runs(text, SPELLINGS):
            if guard_crosses_line(text, start, end):
                continue
            cases.append([text, start, end, rules.is_short_word_between_english(text, start, end, fixer.is_english_word)])
    words = ["Tokyo", "to", "osaka", "api", "the", "kara", "xyz", "Zoom", "zoom", "merge", "a1", "it's", "e-mail", "x"]
    return cases, [[w, fixer.is_english_word(w)] for w in words]


def fix_cases():
    space = {"キョウハ": "今日は", "アシタハヤスミ": "明日は休み", "ハイ": "はい", "ソウデス": "そうです",
             "ワカリマシタ": "わかりました", "ソノホウコウデ": "その方向で"}
    comma = {"キョウハSlack": "今日はSlack", "タベマス": "食べます", "キマス": "来ます", "ノミマス": "飲みます"}
    threshold = {"キョウハ": "今日は", "アシタ": "明日", "アサッテ": "明後日", "キョウハSlack": "今日はSlack",
                 "タベマス": "食べます"}
    kana = {"vercelノセテイヲカエタ": "vercelの設定を変えた", "Vercelノセテイヲカエタ": "Vercelの設定を変えた",
            "honoノAPIヲツクッタ": "honoのAPIを作った", "ホノノAPIヲツクッタ": "炎のAPIを作った"}
    guard = {"ト": "と", "ヲツカウ": "を使う", "キョウハ": "今日は", "ニイク": "に行く"}
    base = fixer_spec(table={"go": "Go"})
    cases = [fix_case(base, s) for s in ("ashitahayasumi", "GitHub think", "goで", "ashitahayasumi 。",
                                          "konnichiha\nnihon", "ka" * 200, "ka" * 3000)]
    known = fixer_spec(extra=["memo"])
    cases += [fix_case(known, "memoを", 5.0), fix_case(known, "memoを", 4.0)]
    cases.append(fix_case(fixer_spec(table={"github": "GitHub"}), "githubを開いて"))
    cases.append(fix_case(fixer_spec({"GitHubニ": "GitHubに"}, table={"github": "GitHub"}), "githubni"))
    cases.append(fix_case(fixer_spec(False) | {"conversions": {"アシタハ": "明日は", "ヤスミ": "休み"}},
                          "ashitaha GitHub yasumi"))
    for s in ("think", "github", "i am so"):
        cases.append(fix_case(fixer_spec(table={"github": "GitHub"}), s))
    cases.append(fix_case(fixer_spec(False) | {"conversions": {"カクニン": "確"}, "reader": {"確": "カク"}}, "kakunin"))
    friendly = fixer_spec(False, weights=LATIN_FRIENDLY) | {"conversions": {"カクニン": "確認"}}
    cases.append(fix_case(friendly | {"table": {"button": "Button"}}, "kakuninButton"))
    cases.append(fix_case(friendly, "kakunin."))
    spaced = fixer_spec(False) | {"conversions": space}
    cases.append(fix_case(spaced | {"conversions": {**space, "キョウハtestdeploy": "今日はtestdeploy"},
                                    "table": {"slack": "Slack", "test": "test", "deploy": "deploy"}},
                          "Slack kyouha test deploy"))
    for s in ("hai, ashitahayasumi.", "e.g. v1.2 3.14 Node.js", "ashitahayasumi...", "ashitahayasumi?", "think, ok.",
              "ashitahayasumi.example.com", "hai,ashitahayasumi.", "wakarimashita.sonohoukoude.",
              "hai ,ashitahayasumi", "hai. ashitahayasumi", "hai\tsoudesu", "hai,\nsoudesu.", "(hai) soudesu"):
        cases.append(fix_case(spaced, s))
    commas = fixer_spec(False) | {"conversions": comma, "table": {"slack": "Slack"}}
    for s in ("kyouha slack, tabemasu", "tabemasu 3, kimasu", "tabemasu , nomimasu"):
        cases.append(fix_case(commas, s))
    thresholds = fixer_spec(False) | {"conversions": threshold, "table": {"slack": "Slack"}}
    for s in ("kyouha, ashita", "kyouha slack, tabemasu", "kyouha,ashita,asatte"):
        cases += fix_cases_at_all_thresholds(thresholds, s)
    kana_spec = fixer_spec(False, weights=KANA_PENALTY) | {"conversions": kana, "table": {"api": "API"}}
    for s in ("vercelnoseteiwokaeta", "Vercelnoseteiwokaeta", "hononoapiwotsukutta"):
        cases.append(fix_case(kana_spec, s))
    guard_spec = fixer_spec(False) | {"conversions": guard, "table": {"slack": "Slack", "zoom": "Zoom"}}
    for s in ("Tokyo to Osaka", "Hi, Tanaka san. Ohayou.", "Mr. Tanaka and Ms. Saito", "Tokyo to Osaka にiku",
              "Tokyo kara Osaka", "Tokyo to"):
        cases.append(fix_case(guard_spec, s))
    for s in ("Slack to Zoom wo tsukau", "kyouha Slack to Zoom wo tsukau", "Tokyo to Osaka\nSlack to Zoom wo tsukau",
              "Tokyo to Osaka, Slack to Zoom\nkyouha"):
        cases += fix_cases_at_all_thresholds(guard_spec, s)
    broad = fixer_spec(table=BUNDLED)
    broad_extra = fixer_spec(table=BUNDLED, extra=["docker", "llama", "send", "made", "demo", "site", "thanks",
                                                 "update", "memo", "osaka", "review", "merge", "branch"],
                             reader={"明日は休み": "アシタハヤスミ"})
    skipped = [t for t in TEST_TEXTS if has_cross_line_guard(t)]
    print(f"改行をまたぐ守りの並びで飛ばした文: {len(skipped)}")
    for s in (t for t in TEST_TEXTS if not has_cross_line_guard(t)):
        cases.append(fix_case(broad, s))
        cases.append(fix_case(broad_extra, s))
    return cases



# --- 2026-11-25 の規則（節・大文字の語がくっついた語・記号の名前・残す語・コマンドの形・複数語の名前） ----------


def test_file_strings():
    """eval/tests の TEST_FILES の、英字を含む短い文字列の定数（出てきた順。同じものは1つ）。"""
    found = []
    for name in TEST_FILES:
        tree = ast.parse((EVAL_DIR / "tests" / name).read_text(encoding="utf-8"))
        for node in ast.walk(tree):
            if isinstance(node, ast.Constant) and isinstance(node.value, str):
                value = node.value
                if 0 < len(value) <= MAX_TEST_STRING_CHARS and "\t" not in value and re.search("[A-Za-z]", value) \
                        and not rules.has_lone_surrogate(value):  # Rust の文字列に入らない
                    found.append(value)
    return list(dict.fromkeys(found))


# この記録のための文（記号の名前・ファイル名・大文字の語・残す語・コマンドの形・複数語の名前）
NEW_TEXTS = [
    "kinou next.jsde tsukutta", "kore ha next.jsdesu", "Next.jsdetsukutta", "next.jsde", "NEXT.JSde tsukau",
    "マズnext.jsde", "マズ next.jsde", "index.jswo hiraku", "main.rsde kaku", "settings.jsonni kaku",
    "example.comni", "vercel.appde", "next.jsnotion", "next.jsdenote", "wi-finitsunagu", "Wi-Fini tsunagu",
    "gpt-4owa ii", "gpt-4owotsukau", "C++kara", "src/index.jswo", "user_list.csvwo", "config.yamlnodesu",
    "NextAuthwotsukau", "GitHubActionsdedeploy shita", "SpringBootto renkei", "SpringBootto Renkei",
    "MyXYZClientno kakunin", "MyXYZClientno returns", "TodoListmode", "FooBarnounwotsukau", "MyArtisan",
    "XMLHttpRequestwoyobu", "AppDelegate", "HelloWorld2no", "npm run buildwo shite kudasai", "git rebase main",
    "docker run", "docker runde", "excel file", "go run main de ugokashite mimasu", "git status wo miru",
    "google drive ni hozon", "visual studio code de hiraku", "i use google drive every day", "github actions de",
    "googledriveni", "Google Drive ni", "open visual studio code", "kyouha slack demo zoom demo",
    "make sure to run the build", "commit shite push", "npm run build made matte kudasai", "issue issue run",
    "NextAuthwo tsukau", "next.js", "Node.jsde", "chart.jsx", "next.json", ".netfoo", "next.js/app",
    # 上限いっぱいの道に、残す道と名前を残す道の枠を取る（Python の試験は "issue " * 6 + "run" を式で作る）
    "issue issue issue issue issue issue run", "issue issue issue issue issue issue run google drive ni",
    "main no note to site wo oite run google drive ni", "google drive ni main no note to site wo oite run build",
    "issue issue issue issue issue issue made", "issue issue issue issue issue issue made matte kudasai",
    # 半分より多いかの規則で、ローマ字の語でもある綴り（made・home）が英単語に数えられて英語の文になる（ユーザー決定 Q6 = A）
    "home made sake",
    "issue issue issue made issue issue issue home", "made issue issue issue issue issue issue",
    # 後ろの語が "." だけ（Python の _following_word は None でなく空の語を返す）
    "kore ha next.jsdesu ...", "SpringBootto ...", "マズnext.js tsukau",
    # 2026-11-26: 大文字の語のあいだの助詞・名前の直後の短い助詞と空白・CLI のオプション・版のある名前・"-" でつないだ名前
    "Use TexttoSpeech here", "Use ModelnoView here", "Use StringtoNumber here", "Use PlankaraCode here",
    "Coca-Colaga suki", "7-Elevende katta", "R2-D2ga ugoku", "No-Code tsuuru wo tsukau", "Rio-Grande ikitai",
    "Summer-Promo tsukatta", "Spider-Manno eiga", "GitHubActionsde CI wo kaku", "MyComponentni props wo watasu",
    "package.jsonno scripts wo miru", "Vue.jsto Nuxt.js wo kurabete", "AmazonPromo code wo", "MyGizmo X ga",
    "FastProto wo tsukau", "MyCrypto returns null", "use the FastProto to render", "MacBookProni ireta",
    "cargo build --release", "pip install -r requirements.txt", "pytest -q wo hashiraseru", "ls -5 de",
    "python3.12de ugokasu", "Python3.12de ugokasu", "gozen9.30ni au", "192.168.0.1de", "v1.2.3de naoshita",
    "iPadAirde miru", "iPadAcrobatde hiraku", "WiFini tsunagu", "GOde kaku", "docker run -it ubuntu",
    "kinou Next.jsde API wo tateta", "Tokyo de API wo",
    # 長い "-" でつないだ語は切らない（上限 64 字。上限ちょうどと、1字超え）
    "A-B" + "x" * 61 + "ga suki", "A-B" + "x" * 62 + "ga suki", "A-B" + "x" * 80 + "ga",
]


def run_spans_case(text, spellings_name, english):
    spellings = {"none": frozenset(), "test": TEST_SPELLINGS, "table": SPELLINGS}[spellings_name]
    spans, respellings = runs.find_run_spans_and_respellings(text, spellings, resolve_words(english))
    return {"text": text, "spellings": spellings_name, "english": english, "runs": [list(s) for s in spans],
            "respellings": sorted([start, spelling] for start, spelling in respellings.items()),
            "dots": sorted(sentence_dots(text))}


def token_cases(texts):
    """語ごとの multi_caps_run・name_split・caps_particle_parts（_scan と同じ語と、後ろの語・さらに後ろの語）。
    english は None と FAKE_WORDS。後ろのさらに後ろの語（second）は、どの例も最後の欄（2026-11-26）。"""
    multi, names, caps = [], [], []
    seen = set()
    for text in texts:
        for match in TOKEN_PATTERN.finditer(text):
            token = match.group().rstrip(".")
            following = runs._following_word(text, match.start() + len(token))
            second = runs._second_word(text, match.start() + len(token), following)
            for spellings_name, spellings in (("table", SPELLINGS), ("test", TEST_SPELLINGS)):
                for english in (None, FAKE_WORDS):
                    key = (token, following, second, spellings_name, english)
                    if key in seen:
                        continue
                    seen.add(key)
                    word = resolve_words(english)
                    multi.append([token, following, spellings_name, english,
                                  runs.multi_caps_run(token, spellings, word, following_word=following,
                                                      second_word=second), second])
                    split = runs.name_split(token, spellings, word, following_word=following, second_word=second)
                    names.append([token, following, spellings_name, english,
                                  None if split is None else [split.end, split.respelling, split.guessed],
                                  runs.starts_with_symbol_name(token), second])
                    parts = runs.caps_particle_parts(token, spellings, word, following_word=following,
                                                     second_word=second)
                    caps.append([token, following, spellings_name, english,
                                 None if parts is None else [list(p) for p in parts], second])
    return multi, names, caps


def path_record(path):
    return [[p.start, p.end, p.output, p.english, p.mark, p.name] for p in path]


def command_form_cases(run_texts):
    """格子の道（区切りを決める前）ごとの typed_names_in_command_form。道具の名前を含む並びだけ。"""
    cases = []
    for run in run_texts:
        if not any(word in TOOL_NAMES for word in run.split(" ")) or len(run) > 60:
            continue
        for table_name in (BUNDLED, "segment"):
            table = TABLE if table_name == BUNDLED else SEGMENT_TABLE
            lattice = seg_module._Lattice(run, table, None, guess.head_spans(run))
            paths = lattice.paths(seg_module.RANKED, seg_module.MAX_SEGMENTATIONS)
            paths += seg_module._name_path(lattice, paths)
            for path in paths:
                cases.append([run, table_name, path_record(path),
                              path_record(seg_module.typed_names_in_command_form(run, table, path))])
    return cases


def respell_cases(texts):
    """respelled_name を、並びの始まりごとに、いくつかの記録で。"""
    cases = []
    for text in texts:
        spans, respellings = runs.find_run_spans_and_respellings(text, SPELLINGS)
        for start, _, _ in spans:
            for respell in sorted({respellings.get(start, ""), "Next.js", "Wi-Fi", "GPT-4o"}):
                for absorb, before in ((0, ""), (1, ""), (0, "、")):
                    record = {"respell": respell, "absorb": [absorb, 0], "punct_before": before}
                    cases.append([text, start, respell, absorb, before, rules.respelled_name(text, start, record)])
    return cases


# コマンドの行かを見る並び（2026-11-26。looks_like_command_line）
COMMAND_LINE_RUNS = ["cargo build", "pip install", "uv run pytest", "cargo", "mazu pip install", "cargo build shite",
                     "go demo", "git  push", "git push ", "", "docker compose up", "npm install"]


def option_cases(texts):
    """空白の後ろの位置ごとの option_at（letters_only の両方。2026-11-26）。"""
    cases = []
    for text in texts:
        for position, ch in enumerate(text):
            if ch == " " or position == len(text) - 1:
                for letters_only in (False, True):
                    cases.append([text, position + 1, letters_only,
                                  rules.option_at(text, position + 1, letters_only=letters_only)])
    return cases


ROUNDING_INPUTS = [0.0625, 0.0005, 1.0005, 2.0005, 3.9995, 3.9996, -0.0005, -1.2345, 4.0004999, 2.675, 1e-9, -0.0625,
                   123.4565, 0.1 + 0.2, 7.0, -3.0, 5.9996 - 2.0]


def margin_case_specs():
    """余裕の丸め（丸める前は閾値より下、丸めると閾値）と、大文字の語がくっついた語の閾値の下限を分ける例。"""
    rounding = fixer_spec(False, weights={LATIN: 5.9996 / 6, OTHER: 1.0}) | {"conversions": {"アシタ": "明日"}}
    caps = {"Authヲツカウ": "Authを使う", "Bootト": "Bootと", "ヲツカウ": "を使う", "レンケイ": "連携"}
    caps_low = fixer_spec(False, weights={LATIN: 1.0, OTHER: 1.0}) | {"conversions": caps}
    caps_high = fixer_spec(False) | {"conversions": caps}
    symbol = {"デツクッタ": "で作った", "キノウ": "昨日", "デス": "です", "ヲヒラク": "を開く", "コレハ": "これは"}
    symbols = fixer_spec(False) | {"conversions": symbol}
    return rounding, caps_low, caps_high, symbols


def new_fix_cases(test_strings):
    rounding, caps_low, caps_high, symbols = margin_case_specs()
    cases = [fix_case(rounding, "ashita", 4.0), fix_case(rounding, "ashita", 4.0005), fix_case(rounding, "ashita", 3.0)]
    for source in ("NextAuthwotsukau", "SpringBootto renkei", "kyouha NextAuthwotsukau"):
        for spec in (caps_low, caps_high):
            cases += fix_cases_at_all_thresholds(spec, source)
    for source in ("kinou next.jsde tsukutta", "next.jsdetsukutta", "kore ha next.jsdesu", "index.jswo hiraku",
                   "マズ next.jsde", "NEXT.JSde tsukutta"):
        cases += fix_cases_at_all_thresholds(symbols, source)
    cases.append(fix_case(symbols, "next.jsde tsukutta", 100.0))
    fake = fixer_spec(table=BUNDLED, extra=FAKE_WORDS, reader={"明日は休み": "アシタハヤスミ"})
    plain = fixer_spec(table=BUNDLED)
    for source in dict.fromkeys(NEW_TEXTS + test_strings):
        if has_cross_line_guard(source) or source in TEST_TEXTS:
            continue
        cases.append(fix_case(plain, source))
        cases.append(fix_case(fake, source))
    return cases


def materialize_cases(fix_cases_list):
    """閾値 4 で直した記録から、閾値ごとに作り直した出力（Python の romaji_full_eval.materialize）。"""
    cases = []
    for index, case in enumerate(fix_cases_list):
        if case["threshold"] != 4.0 or not case["records"]:
            continue
        row = {"source": case["source"], "records": case["records"]}
        for threshold in sorted(set(thresholds_to_check(case["records"]) + [0.0, 2.0, 6.0, 8.0])):
            cases.append([index, threshold, materialize(row, threshold)])
    return cases


def sections_record():
    return {"tools": sorted(TOOL_NAMES), "commands": sorted(COMMAND_WORDS),
            "symbols": [[k, v] for k, v in SYMBOL_NAMES.items()],
            "multi_words": [[k, v] for k, v in MULTI_WORD_NAMES.items()]}


def sources():
    return {name: hashlib.sha256((EVAL_DIR / "nogoji_eval" / name).read_bytes()).hexdigest() for name in SOURCE_FILES}


def main():
    rng = random.Random(SEED)
    reading_inputs = ["ashitahayasumidesu", "shichitsu", "sititu", "jizi", "fuhu", "shasya", "jajya", "honwoyomu",
                      "kanji", "hon", "honnn", "kin'en", "kinen", "konnichiha", "kitte", "zasshi", "matcha", "maccha",
                      "xtu", "ltu", "ltsu", "xya", "me-ru", "github", "think", "", "onna", "ka'ki",
                      "onnaonnaonnaonnaonna", "kya", "la", "llama", "fa", "n'", "nnn", "nnna", "tch", "Ka", "a b"]
    reading_inputs += [random_romaji(rng) for _ in range(RANDOM_READINGS)]
    test_runs = list(dict.fromkeys(text[a:b] for text in TEST_TEXTS for a, b in find_runs(text, SPELLINGS)))
    run_inputs = list(test_runs)
    run_inputs += [random_romaji(rng) for _ in range(RANDOM_RUNS)]
    run_inputs += ["Ve" + random_romaji(rng, extra=False) for _ in range(20)]
    test_strings = [t for t in test_file_strings() if t not in TEST_TEXTS and t not in NEW_TEXTS]
    texts = TEST_TEXTS + NEW_TEXTS + test_strings + [random_text(rng) for _ in range(RANDOM_TEXTS)]
    texts = [t for t in texts if not has_spelling_tie(t, SPELLINGS) and not has_spelling_tie(t, TEST_SPELLINGS)]
    new_texts = [t for t in NEW_TEXTS + test_strings if t in texts]
    new_runs = list(dict.fromkeys((text[a:b], kind) for text in new_texts
                                  for a, b, kind in runs.find_run_spans(text, SPELLINGS, resolve_words(FAKE_WORDS))))
    absorb, after, before = rule_cases(texts)
    guards, english_words = guard_cases(texts)
    multi_caps, name_splits, caps_particles = token_cases(texts)
    fixes = fix_cases() + new_fix_cases([t for t in test_strings if t in texts])
    record = {
        "sources": sources(),
        "table": [[key, spelling] for key, spelling in TABLE.items()],
        "edges": [[text, start, [list(e) for e in romaji_edges(text, start)]]
                  for text in reading_inputs[:60] for start in range(len(text))],
        "readings": [[text, romaji_readings(text)] for text in reading_inputs],
        "fake_english": FAKE_ENGLISH,
        "sections": sections_record(),
        "runs": [run_spans_case(text, name, english) for text in texts for name in ("none", "test", "table")
                 for english in (None, FAKE_WORDS)],
        "multi_caps": multi_caps,
        "name_split": name_splits,
        "caps_particle": caps_particles,
        "glued": [[token, has_glued_romaji_tail(token)] for token in
                  ["Vercelnoseteiwokaeta", "Tanakasanni", "Saito", "Hirano", "Gotandade", "Figmade", "Vercelno",
                   "Tokyo", "Nihongo", "Desktop", "Another", "Saitowo", "Ashitahayasumidesu", "Abcdekara"]],
        "guess": [guess_case(run) for run in run_inputs],
        "segment": [segment_case(run, {}) for run in run_inputs]
        + [segment_case(run, SEGMENT_TABLE) for run in test_runs]
        + [segment_case(run, BUNDLED, ["docker", "llama", "send", "made", "sum", "git", "hub", "memo"])
           for run in test_runs]
        + [segment_case(run, table, extra, kind != runs.MULTI_CAPS_KIND) for run, kind in new_runs
           for table, extra in ((BUNDLED, None), (BUNDLED, FAKE_WORDS), ({}, FAKE_WORDS))]
        + [segment_case(run, BUNDLED, FAKE_WORDS, False) for run, kind in new_runs if kind != runs.MULTI_CAPS_KIND
           and run[:1].isupper()],
        "command_form": command_form_cases([run for run, _ in new_runs] + test_runs),
        "command_line": [[run, looks_like_command_line(run, TABLE)]
                         for run in dict.fromkeys([run for run, _ in new_runs] + test_runs + COMMAND_LINE_RUNS)],
        "option_at": option_cases(texts),
        "phrase": [[run, extra, looks_like_english_phrase(run, SEGMENT_TABLE, None if extra is None
                                                          else frozenset(extra).__contains__)]
                   for run in run_inputs + ["i made a demo site", "thanks for the update", "kyou no kaigi made",
                                            "github no issue wo miru", "a b", "x"]
                   for extra in (None, ["made", "demo", "site", "thanks", "update"])]
        + [[run, extra, looks_like_english_phrase(run, TABLE, resolve_words(extra)), BUNDLED]
           for run in dict.fromkeys([run for run, _ in new_runs] + test_runs) for extra in (None, FAKE_WORDS)],
        "absorb": absorb,
        "punct_after": after,
        "punct_before": before,
        "clean": [[o, r, rules.clean_conversion(o, r)] for o, r in
                  [("こんにちは。", "コンニチハ"), ("はい。", "ハイ。"), ("はい、そうです", "ハイソウデス"), ("。", "マル"),
                   ("はい!", "ハイ"), ("はい?", "ハイ?"), ("", "ア"), ("a.b", "ア.ビ"), ("あ、", "ア、"), ("あ。。", "ア")]],
        "reading_matches": [[a, b, rules.reading_matches(a, b)] for a, b in
                            [("キョウハGitHubノ", "キョウハGitHubノ"), ("キョウハノ", "きょうはGitHubの"),
                             ("ゴカクニニタダケ", "ゴカクニンイタダケ"), ("ア イ", "アイ"), ("アーイ", "アイ"),
                             ("ａア", "ア"), ("", "")]],
        "english_preserved": [[o, w, rules.english_preserved(o, w)] for o, w in
                              [("今日はGitHubのissue", ["GitHub", "issue"]), ("今日はgithubのissue", ["GitHub", "issue"]),
                               ("今日はのissue", ["GitHub", "issue"]), ("明日は休み", []), ("ａ", []), ("ab", ["a", "b"])]],
        "choose": [[orig, [[o.text, o.lm, o.converted_table_words, o.extra_penalty] for o in options], threshold,
                    list(_choose(orig, options, threshold))] for orig, options, threshold in CHOOSE_CASES],
        "short_word": guards,
        "english_word": english_words,
        "respelled": respell_cases(new_texts),
        "run_threshold": [[t, multi_caps, rules.run_threshold(t, multi_caps)]
                          for t in (-1e9, 0.0, 4.0, 5.999, 6.0, 6.5, 20.0) for multi_caps in (False, True)],
        "rounding": [[x, round(x, rules.MARGIN_DIGITS)] for x in ROUNDING_INPUTS],
        "fix": fixes,
        "materialize": materialize_cases(fixes),
    }
    # 利用者の語の例（新しい鍵だけ。今までの鍵の中身は変えない）
    record.update(user_word_cases(sys.modules[__name__], EVAL_DIR))
    OUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    OUT_PATH.write_text(json.dumps(record, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")
    counts = {key: len(value) for key, value in record.items() if isinstance(value, list)}
    print(f"{OUT_PATH}: {counts}")


def _choose(orig, options, threshold):
    chosen, margin = rules.choose(orig, options, threshold=threshold)
    return (None if chosen is None else chosen.text), margin


CHOOSE_CASES = [
    (-13.0, [rules.Option("明日", -10.0, 0)], 4.0),
    (-15.0, [rules.Option("明日", -10.0, 0)], 4.0),
    (-16.0, [rules.Option("後", -10.0, 1)], 4.0),
    (-30.0, [rules.Option("のてに", -10.0, 1), rules.Option("noteに", -11.0, 0)], 4.0),
    (-1.0, [], 4.0),
    (-19.0, [rules.Option("メモ", -10.0, 0, 6.0)], 4.0),
    (-20.0, [rules.Option("あ", -10.0, 0), rules.Option("い", -10.0, 0)], 4.0),
    (-20.0, [rules.Option("あ", -10.0, 0), rules.Option("い", -7.0, 1)], -1e9),
]

if __name__ == "__main__":
    main()
