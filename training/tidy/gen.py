# Synthetic training data for Yapp's cleanup tagger.
#
# Takes clean conversational text, adds the disfluencies people say when
# dictating, written the way Parakeet writes them (punctuated, cased), and
# labels every input word with what the tagger must do to get the clean text
# back: delete it, or keep it with a punctuation and case fix.
#
# usage: gen.py <out.jsonl> <count> [seed]
import json, random, re, sys

from datasets import load_dataset

PUNCT = ["keep", "none", ",", ".", "?"]
CASE = ["keep", "upper", "lower"]
LABELS = ["D"] + [f"K|{p}|{c}" for p in PUNCT for c in CASE]

WORD = re.compile(r"^([A-Za-z0-9][A-Za-z0-9'’-]*)([,.?!]?)$")

FILLERS = ["um", "uh", "er", "hmm", "erm", "uh", "um"]
PHRASE_FILLERS = [["you", "know"], ["I", "mean"], ["like"], ["sort", "of"], ["kind", "of"], ["basically"], ["so"], ["well"]]
EDITS = [["no", "wait"], ["sorry"], ["I", "mean"], ["actually"], ["no"], ["or", "rather"], ["no", "no"], ["wait"], ["let", "me", "rephrase"],
         ["cancel", "that"], ["never", "mind"], ["make", "that"], ["correction"], ["no", "sorry"], ["sorry", "I", "mean"], ["change", "that", "to"], ["not"]]
CATEGORIES = [
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "twenty", "thirty", "fifty", "hundred"],
    [str(n) for n in range(1, 13)] + ["15", "20", "30", "45", "50", "100"],
    ["red", "blue", "green", "black", "white", "yellow"],
    ["morning", "afternoon", "evening", "tonight", "tomorrow", "today", "yesterday"],
    ["Alex", "Jordan", "Sam", "Priya", "Maria", "Marta", "Tom", "Jake", "Emily", "Michael", "Chen", "Fatima", "Lucas", "Olivia", "Noah", "Aisha"],
    ["staging", "production", "main", "dev", "Slack", "email", "Zoom", "Teams"],
]
NAMES = CATEGORIES[-2]
EMPHATIC = {"so", "very", "really", "yes", "no", "much", "many", "long", "far", "big", "bye", "please", "more"}
CAT_OF = {w.lower(): c for c in CATEGORIES for w in c}


def sentences(limit):
    """Clean utterances whose words are plain: letters, digits, apostrophes, one trailing , . ? !"""
    ds = load_dataset("allenai/soda", split="train", streaming=True)
    n = 0
    for row in ds:
        for turn in row["dialogue"]:
            toks = turn.split()
            if not 4 <= len(toks) <= 70:
                continue
            words = [WORD.match(t) for t in toks]
            if not all(words):
                continue
            yield [(m.group(1), m.group(2)) for m in words]
            n += 1
            if n >= limit:
                return


class Tok:
    """One input word: its letters, trailing punctuation, and the clean word it
    came from (None for an inserted disfluency)."""

    def __init__(self, core, trail, target=None):
        self.core, self.trail, self.target = core, trail, target


def cap(w):
    return w[:1].upper() + w[1:]


def low(w):
    # Never lowercase "I" or an acronym.
    if w == "I" or w.startswith("I'") or (len(w) > 1 and w[:2].isupper()):
        return w
    return w[:1].lower() + w[1:]


def label(t):
    if t.target is None:
        return "D"
    core, trail = t.target
    p = "keep" if t.trail == trail else ("none" if trail == "" else ("." if trail == "!" else trail))
    if p == "keep" and trail == "!":
        p = "keep"
    c = "keep" if t.core == core else ("upper" if cap(t.core) == core else ("lower" if low(t.core) == core else None))
    if c is None:
        return None
    return f"K|{p}|{c}"


def starts_sentence(toks, i):
    return i == 0 or toks[i - 1].trail in (".", "?", "!")


def insert_words(toks, i, words, trail_last=","):
    """Inserts a filler phrase before toks[i], the way Parakeet writes it:
    "Um, so" at a sentence start, "and, um, the" inside one."""
    at_start = starts_sentence(toks, i)
    new = []
    for j, w in enumerate(words):
        core = cap(w) if (at_start and j == 0) else w
        new.append(Tok(core, trail_last if j == len(words) - 1 else ""))
    if at_start and i < len(toks):
        toks[i].core = low(toks[i].core) if random.random() < 0.7 else toks[i].core
    elif i > 0 and toks[i - 1].trail == "" and random.random() < 0.7:
        toks[i - 1].trail = ","
    toks[i:i] = new


def add_filler(toks):
    i = random.randrange(len(toks) + 1) if random.random() < 0.6 else 0
    if i == len(toks):
        i = len(toks) - 1
    insert_words(toks, i, [random.choice(FILLERS)])


def add_phrase_filler(toks):
    i = random.randrange(1, len(toks)) if len(toks) > 1 else 0
    insert_words(toks, i, random.choice(PHRASE_FILLERS))


def add_repeat(toks):
    i = random.randrange(len(toks))
    if toks[i].core.lower() in EMPHATIC:
        return
    n = random.choice([1, 1, 1, 2])
    span = toks[i:i + n]
    if not span or any(t.trail for t in span[:-1]):
        return
    copies = [Tok(t.core, "") for t in span]
    if random.random() < 0.4:
        copies[-1].trail = ","
    toks[i:i] = copies


def add_restart(toks):
    """A false start: the first few words of a clause, abandoned, then said again
    or replaced: "We should, I think we should go"."""
    starts = [i for i in range(len(toks)) if starts_sentence(toks, i)]
    i = random.choice(starts)
    end = i
    while end < len(toks) and toks[end].trail == "":
        end += 1
    if end - i < 3:
        return
    n = random.randint(1, min(4, end - i - 1))
    head = [Tok(t.core, "") for t in toks[i:i + n]]
    if random.random() < 0.5:
        # A different start that goes nowhere.
        alt = random.choice([["I", "was"], ["So", "the"], ["We", "need"], ["It's"], ["The"], ["What", "if"], ["I", "think"]])
        head = [Tok(w, "") for w in alt]
        if i == 0 or starts_sentence(toks, i):
            head[0].core = cap(head[0].core)
    head[-1].trail = random.choice([",", ",", ".", ""])
    if head[-1].trail != "." and starts_sentence(toks, i):
        toks[i].core = low(toks[i].core)
    toks[i:i] = head


def add_emphasis(toks):
    """A repeat said on purpose, which must stay: "so, so sorry", "very, very
    good", "yes, yes". Both copies are part of the clean text."""
    spots = [i for i, t in enumerate(toks) if t.core.lower() in EMPHATIC and t.trail == "" and t.target is not None]
    if not spots:
        return False
    i = random.choice(spots)
    t = toks[i]
    sep = random.choice([",", ""])
    second = Tok(low(t.core), "", (low(t.core), ""))
    t.trail = sep
    t.target = (t.target[0], sep)
    toks[i + 1:i + 1] = [second]
    return True


def add_name_swap(toks):
    """Ends a sentence with a corrected name: "Send the file to Alex, sorry, to Jordan."."""
    ends = [j for j, t in enumerate(toks) if t.trail in (".", "?", "!") and t.target is not None]
    if not ends:
        return False
    j = random.choice(ends)
    end = toks[j].trail
    toks[j].trail = ""
    toks[j].target = (toks[j].target[0], "")
    right = random.choice(NAMES)
    prep = random.choice(["to", "with", "for", "from", "and"])
    toks[j + 1:j + 1] = [Tok(prep, "", (prep, "")), Tok(right, end, (right, end))]
    return add_correction(toks, at=j + 2)


def add_correction(toks, at=None):
    """A self-correction: "on Tuesday, no wait, Thursday". The wrong word and the
    edit phrase go; the right word stays."""
    spots = [i for i, t in enumerate(toks) if t.core.lower() in CAT_OF]
    if at is not None:
        spots = [at]
    if not spots:
        return False
    i = random.choice(spots)
    cat = CAT_OF[toks[i].core.lower()]
    wrong = random.choice([w for w in cat if w.lower() != toks[i].core.lower()])
    if toks[i].core[:1].isupper() and not wrong[:1].isupper():
        wrong = cap(wrong)
    if starts_sentence(toks, i) or random.random() < 0.5:
        # Say the words before it again: "meet on Tuesday, no wait, meet on Thursday".
        back = 0
    else:
        back = 0
        while back < 2 and i - back - 1 >= 0 and toks[i - back - 1].trail == "" and not starts_sentence(toks, i - back):
            back += 1
    edit = random.choice(EDITS)
    form = random.random()
    new = [Tok(t.core, "") for t in toks[i - back:i]] + [Tok(wrong, ",")]
    if form < 0.6:
        new += [Tok(w, "") for w in edit]
        new[-1].trail = ","
    else:
        # Parakeet sometimes writes a full stop: "Tuesday. No wait, Thursday."
        new[-1 - 0].trail = "."
        new += [Tok(cap(edit[0]) if j == 0 else w, "") for j, w in enumerate(edit)]
        new[-1].trail = ","
    toks[i - back:i - back] = new
    return True


def short_correction():
    """A dictation that is only a correction: "Tuesday. No wait. Thursday."."""
    cat = random.choice(CATEGORIES)
    right, wrong = random.sample(cat, 2)
    edit = random.choice(EDITS)
    stop = random.choice([",", "."])
    toks = [Tok(cap(wrong), stop)]
    for j, w in enumerate(edit):
        toks.append(Tok(cap(w) if (j == 0 and stop == ".") else w, ""))
    toks[-1].trail = random.choice([",", "."])
    end = random.choice([".", ".", "?", ""])
    after_stop = toks[-1].trail == "."
    toks.append(Tok(cap(right) if after_stop or right[:1].isupper() else right, end, (cap(right), end)))
    labels = [label(t) for t in toks]
    if None in labels:
        return None
    return {"words": [t.core + t.trail for t in toks], "labels": labels, "target": cap(right) + end, "ops": ["short_correction"]}


def build(words):
    toks = [Tok(c, p, (c, p)) for c, p in words]
    ops = []
    r = random.random()
    if r < 0.15:
        pass  # clean text must come back unchanged
    else:
        k = random.choice([1, 1, 2, 2, 3])
        for _ in range(k):
            op = random.choices(
                [add_filler, add_phrase_filler, add_repeat, add_restart, add_correction, add_name_swap, add_emphasis],
                weights=[2, 2, 2, 2, 3, 1, 1],
            )[0]
            if op(toks) is False:
                add_restart(toks)
            ops.append(op.__name__)
    # Parakeet sometimes misses punctuation at a seam.
    for t in toks:
        if t.trail == "," and random.random() < 0.05:
            t.trail = ""
    labels = [label(t) for t in toks]
    if None in labels:
        return None
    target = " ".join(t.target[0] + t.target[1] for t in toks if t.target is not None)
    return {"words": [t.core + t.trail for t in toks], "labels": labels, "target": target, "ops": ops}


def apply(words, labels):
    """What the app does with the tags. Used to check every example renders
    back to its clean text."""
    out = []
    for w, l in zip(words, labels):
        if l == "D":
            continue
        _, p, c = l.split("|")
        m = re.match(r"^(.*?)([,.?!]*)$", w)
        core, trail = m.group(1), m.group(2)
        if c == "upper":
            core = cap(core)
        elif c == "lower":
            core = low(core)
        if p != "keep":
            trail = "" if p == "none" else p
        out.append(core + trail)
    return " ".join(out)


def main():
    out, count = sys.argv[1], int(sys.argv[2])
    random.seed(int(sys.argv[3]) if len(sys.argv) > 3 else 0)
    n = bad = 0
    with open(out, "w") as f:
        for words in sentences(count * 2):
            ex = short_correction() if random.random() < 0.03 else build(words)
            if ex is None:
                bad += 1
                continue
            got = apply(ex["words"], ex["labels"])
            if got != ex["target"]:
                # "!" stays "!" through keep; only a mismatch the tags can't express is dropped.
                bad += 1
                continue
            f.write(json.dumps(ex) + "\n")
            n += 1
            if n >= count:
                break
    print(f"wrote {n}, dropped {bad}")


if __name__ == "__main__":
    main()
