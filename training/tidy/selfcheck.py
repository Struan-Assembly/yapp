# Checks the Tidy v3 data pipeline without torch, datasets or a model:
#   python3 selfcheck.py
# - gen.apply writes what tidy::apply in crates/yapp-core/src/tidy.rs writes
# - every generated structural example round-trips through apply and labels_for
# - labels_for rejects any clean text that adds, reorders or rewrites a word
# - every row of handset.jsonl and structure-handset.jsonl is expressible in labels
# - metrics.score counts breaks as expected
import json, os, random, sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import gen
from gen import LABELS, apply
from llmgen import labels_for
from metrics import score


def check(cond, msg):
    if not cond:
        sys.exit("FAIL: " + msg)


# Shared vectors: the same words, labels and output as the Rust tests
# `renders_paragraphs_and_lists` and `no_blank_line_before_the_first_word`.
K, P, B, N = "K|keep|keep|none", "K|keep|keep|para", "K|keep|keep|bullet", "K|keep|keep|num"
VECTORS = [
    ("Hi all. Bring milk eggs bread. Steps plan build ship Thanks.".split(), [K, K, P, B, B, B, P, N, N, N, P],
     "Hi all.\n\nBring\n- milk\n- eggs\n- bread.\n\nSteps\n1. plan\n2. build\n3. ship\n\nThanks."),
    ("a b c d e f".split(), [N, N, B, B, N, N], "1. a\n2. b\n- c\n- d\n1. e\n2. f"),
    ("a b".split(), [B, B], "- a\n- b"),
    ("Um, hello there. Bye.".split(), ["D", K, K, P], "hello there.\n\nBye."),
    ("Um, hello there. Bye.".split(), ["D", P, K, P], "hello there.\n\nBye."),
]
rust = open(os.path.join(HERE, "../../crates/yapp-core/src/tidy.rs")).read()
for words, labels, want in VECTORS[:3]:
    if "Hi all." in want:
        # "Hi all.\n\nBring\n- milk..." is the Rust test's literal; Rust writes it with a "Hi" "all." split.
        words = ["Hi", "all.", "Bring", "milk", "eggs", "bread.", "Steps", "plan", "build", "ship", "Thanks."]
    check(apply(words, labels) == want, f"apply vector {want!r}")
    check(want.replace("\n", "\\n") in rust, f"vector no longer in tidy.rs tests: {want!r}")
check(apply(*VECTORS[3][:2]) == VECTORS[3][2], "no break before the first word")
check(apply(["Um,", "hello", "there.", "Bye."], ["D", P, K, P]) == "hello there.\n\nBye.", "first word break ignored")
check(apply(["Um,", "hello"], ["D", "K|,|upper|bullet"]) == "- Hello,", "bullet at start")
check(apply(["a.", "b."], ["K|keep|keep", "K|none|upper"]) == "a. B", "v2 labels still apply")
check(len(LABELS) == 1 + 5 * 3 * 4 and len(set(LABELS)) == len(LABELS), "label space")

# Generated structure.
random.seed(7)
seen = {}
for _ in range(4000):
    ex = gen.structure()
    if ex is None:
        continue
    kind = ex["ops"][0]
    seen[kind] = seen.get(kind, 0) + 1
    check(all(l in LABELS for l in ex["labels"]), f"label outside LABELS in {ex}")
    check(apply(ex["words"], ex["labels"]) == ex["target"], f"apply mismatch: {ex}")
    said = " ".join(ex["words"])
    again = labels_for(said, ex["target"])
    check(again is not None and apply(ex["words"], again) == ex["target"], f"labels_for round trip: {said!r} -> {ex['target']!r}")
    breaks = [l for l in ex["labels"] if l.split("|")[-1] in ("para", "bullet", "num")]
    if kind == "negative":
        check(not breaks and "\n" not in ex["target"], f"negative got a break: {ex}")
    if kind == "bullet":
        check(any(l.endswith("bullet") for l in ex["labels"]), "bullet example without a bullet")
    if kind == "numbered":
        check(any(l.endswith("num") for l in ex["labels"]), "numbered example without a number")
    if kind == "paragraphs":
        check(any(l.endswith("para") for l in ex["labels"]), "paragraph example without a break")
    # Disfluency labels inside lists: some examples delete more than their cues.
check(set(seen) == {"bullet", "numbered", "paragraphs", "message", "negative"}, f"kinds {seen}")
print("generated", seen)

# Plain prose still works with 4-part labels.
for _ in range(200):
    ex = gen.build([(w.rstrip(",."), "." if i == 5 else "") for i, w in enumerate("we should really meet on Tuesday at noon".split())])
    check(ex is None or apply(ex["words"], ex["labels"]) == ex["target"], "plain build round trip")

# labels_for rejects what the tagger cannot write.
said = "I have two things. Check the logs. Also, update the docs."
good = "I have two things.\n- Check the logs.\n- Update the docs."
check(labels_for(said, good) is not None, "good structured clean")
for name, bad in {
    "added word": "I have two things.\n- Check all the logs.\n- Update the docs.",
    "reordered": "I have two things.\n- Update the docs.\n- Check the logs.",
    "rewritten": "I have two things.\n- Verify the logs.\n- Update the docs.",
    "one item list": "I have two things.\n- Check the logs. Update the docs.",
    "bad numbering": "I have two things.\n2. Check the logs.\n3. Update the docs.",
    "plain line in a block": "I have two things.\nCheck the logs.\n- Update the docs.",
    "list straight after a paragraph break": "I have two things.\n\n- Check the logs.\n- Update the docs.",
    "bare marker": "I have two things.\n-\n- Update the docs.",
}.items():
    check(labels_for(said, bad) is None, f"labels_for accepted {name}")
check(labels_for("First, build it. Second, run it.", "1. Build it.\n2. Run it.") is not None, "numbered clean")
check(labels_for("Hi. Bye.", "Hi.\n\nBye.") == ["K|keep|keep|none", "K|keep|keep|none".replace("none", "para")], "paragraph labels")

# Test sets: every row must be expressible in labels and render back exactly.
counts = {}
for name in ("handset.jsonl", "structure-handset.jsonl", "llm-handset.jsonl", "laptop.jsonl"):
    rows = [json.loads(l) for l in open(os.path.join(HERE, name)) if l.strip()]
    for r in rows:
        labels = labels_for(r["in"], r["out"])
        check(labels is not None, f"{name}: no labels for {r['in']!r} -> {r['out']!r}")
        check(all(l in LABELS for l in labels), f"{name}: label outside LABELS for {r['in']!r}")
        check(apply(r["in"].split(), labels) == r["out"], f"{name}: apply mismatch for {r['in']!r}")
    counts[name] = len(rows)
check(counts["structure-handset.jsonl"] >= 40, "structure-handset.jsonl has fewer than 40 rows")
rows = [json.loads(l) for l in open(os.path.join(HERE, "structure-handset.jsonl"))]
bullets = sum("\n- " in r["out"] or r["out"].startswith("- ") for r in rows)
nums = sum("1. " in r["out"] for r in rows)
paras = sum("\n\n" in r["out"] for r in rows)
neg = sum(r["in"].replace("um, ", "").replace("uh, ", "") == r["out"] or "\n" not in r["out"] for r in rows)
fixes = sum(any(w in r["in"] for w in ("no wait", "sorry", "um", "uh", ", the,")) and "\n" in r["out"] for r in rows)
check(min(bullets, nums, paras, neg, fixes) >= 5, f"handset coverage {bullets=} {nums=} {paras=} {neg=} {fixes=}")
print("test sets", counts, f"bullets={bullets} numbered={nums} paragraphs={paras} no-break={neg} list/para with disfluency={fixes}")

# Metrics on a small batch: columns are sub-tokens, -100 is not scored.
names = LABELS
ix = {l: i for i, l in enumerate(names)}
lab = np.array([ix["D"], ix[K], ix[B], ix[B], ix[N], ix[P], -100, ix[K]])
pred = np.array([ix["D"], ix[B], ix[B], ix[K], ix[N], ix[K], ix[B], ix[K]])
m = score(pred, lab, names)
# delete: 1 of 1. breaks wanted: B, B, N, P (4); made: B(wrong spot: lab K), B, N (3, the -100 one is ignored); right: B, N.
check(m["delete_precision"] == 1 and m["delete_recall"] == 1, f"delete metrics {m}")
check(abs(m["break_precision"] - 2 / 3) < 1e-9 and abs(m["break_recall"] - 2 / 4) < 1e-9, f"break metrics {m}")
check(abs(m["word_acc"] - 4 / 7) < 1e-9, f"word_acc {m}")
print("metrics", {k: round(float(v), 3) for k, v in m.items()})
print("ok")
