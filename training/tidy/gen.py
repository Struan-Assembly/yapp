# Synthetic training data for Yapp's cleanup tagger.
#
# Takes clean conversational text, adds the disfluencies people say when
# dictating, written the way Parakeet writes them (punctuated, cased), and
# labels every input word with what the tagger must do to get the clean text
# back: delete it, or keep it with a punctuation and case fix.
#
# Tidy v3 adds structure. Every kept word also says what comes before it
# (`K|<punct>|<case>|<break>`): nothing, a blank line, a bullet or a numbered
# item. The labeling rules for structure, kept the same in every generator:
#   - A numbered list is two or more items, each opened by a spoken sequence cue
#     at a sentence start ("First,", "Second,", "Step one,", "Number two,",
#     "Finally,"). The cue words are deleted, because the renderer writes the
#     number; the item's first word takes `num`.
#   - A bullet list is two or more items said as separate sentences after an
#     intro or a list cue ("Also,", "Next,", "And finally,"). Connector cues are
#     deleted; the item's first word takes `bullet`.
#   - A paragraph break (`para`) goes on the first word of a block after a
#     topic shift: greeting, body, sign-off. Never on the first kept word.
#   - Prose that only mentions "first", "second", "one of the two" and a single
#     lone cue never gets a break: every word is `none`.
#
# usage: gen.py <out.jsonl> <count> [seed] [structure share, default 0.3]
#        gen.py <out.jsonl> <count> [seed] 1     (structure only, no SODA download)
import json, random, re, sys

PUNCT = ["keep", "none", ",", ".", "?"]
CASE = ["keep", "upper", "lower"]
BREAK = ["none", "para", "bullet", "num"]
LABELS = ["D"] + [f"K|{p}|{c}|{b}" for p in PUNCT for c in CASE for b in BREAK]

WORD = re.compile(r"^([A-Za-z0-9][A-Za-z0-9'’-]*)([,.?!]?)$")

FILLERS = ["um", "uh", "er", "hmm", "erm", "uh", "um"]
PHRASE_FILLERS = [["you", "know"], ["I", "mean"], ["like"], ["sort", "of"], ["kind", "of"], ["basically"], ["so"], ["well"]]
EDITS = [["no", "wait"], ["sorry"], ["I", "mean"], ["actually"], ["no"], ["or", "rather"], ["no", "no"], ["wait"], ["let", "me", "rephrase"],
         ["cancel", "that"], ["never", "mind"], ["make", "that"], ["correction"], ["no", "sorry"], ["sorry", "I", "mean"], ["change", "that", "to"]]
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
    from datasets import load_dataset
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

    def __init__(self, core, trail, target=None, brk="none"):
        self.core, self.trail, self.target, self.brk = core, trail, target, brk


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
    return f"K|{p}|{c}|{t.brk}"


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
    spots = [i for i, t in enumerate(toks) if t.core.lower() in CAT_OF and t.target is not None]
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


def corrupt(toks, ops, always=False, pool=None):
    """Adds one to three disfluencies to `toks` in place, the way build does for
    plain prose. `always` skips the 15% that stay clean."""
    if not always and random.random() < 0.15:
        return  # clean text must come back unchanged
    for _ in range(random.choice([1, 1, 2, 2, 3])):
        op = random.choices(
            pool or [add_filler, add_phrase_filler, add_repeat, add_restart, add_correction, add_name_swap, add_emphasis],
            weights=None if pool else [2, 2, 2, 2, 3, 1, 1],
        )[0]
        if op(toks) is False:
            add_restart(toks)
        ops.append(op.__name__)


def finish(toks, ops):
    """Turns tokens into an example, or None when a label cannot express the target."""
    # Parakeet sometimes misses punctuation at a seam.
    for t in toks:
        if t.trail == "," and random.random() < 0.05:
            t.trail = ""
    labels = [label(t) for t in toks]
    if None in labels:
        return None
    return {"words": [t.core + t.trail for t in toks], "labels": labels, "target": render(toks), "ops": ops}


def render(toks):
    """The clean text the tokens stand for, written from their breaks alone and
    not through apply: a blank line before a paragraph, "- " per bullet, "1. "
    "2. " per numbered item (counting again after a paragraph or a bullet)."""
    out, number = "", 0
    for t in toks:
        if t.target is None:
            continue
        word = t.target[0] + t.target[1]
        if t.brk == "none":
            out += (" " if out else "") + word
            continue
        if t.brk == "para":
            number = 0
            out += ("\n\n" if out else "") + word
        elif t.brk == "bullet":
            number = 0
            out += ("\n" if out else "") + "- " + word
        else:
            number += 1
            out += ("\n" if out else "") + f"{number}. " + word
    return out


def build(words):
    toks = [Tok(c, p, (c, p)) for c, p in words]
    ops = []
    corrupt(toks, ops)
    return finish(toks, ops)


# ---- structure: lists, paragraphs and hard negatives, from templates ----

NAME_POOL, DAY_POOL, NUM_POOL = CATEGORIES[6], CATEGORIES[0], [str(n) for n in range(2, 12)]
SLOTS = {
    "thing": ["logs", "tests", "build", "dashboard", "backlog", "staging server"],
    "doc": ["docs", "readme", "roadmap", "slides", "release notes"],
    "room": ["conference room", "big room", "studio", "boardroom"],
}
ACTIONS = [
    "check the {thing}", "update the {doc}", "email {name} about the {thing}", "call {name} on {day}",
    "book the {room} for {day}", "send the invoice to {name}", "review the pull request", "move the meeting to {day}",
    "order {num} more laptops", "fix the login bug", "write the {doc}", "ask {name} to approve the budget",
    "schedule a call with {name} at {num}", "back up the database", "renew the domain", "clean up the {thing}",
    "pick up {name} from the airport on {day}", "print {num} copies of the agenda", "test the {thing} again",
]
GROCERIES = ["milk", "eggs", "bread", "coffee", "apples", "rice", "butter", "batteries", "paper towels", "dish soap", "tomatoes", "pasta"]
BULLET_INTROS = [
    "I have {n} things for today.", "We need to get a few things done.", "Here is what is left.", "A few things before the launch.",
    "Okay, the plan for this week.", "Things to do before {day}.", "Here is the list.", "So there are {n} things we should do.",
]
NUM_INTROS = ["Here are the steps.", "To deploy, follow these steps.", "Here is how to set it up.", "The plan has {n} steps.", "Okay, here is the process."]
MIDDLE_CUES = [["Also,"], ["Next,"], ["Then,"], ["And", "then,"], ["After", "that,"], ["Also,"]]
LAST_CUES = [["And", "finally,"], ["Finally,"], ["Last,"], ["And", "last,"]]
ORDINALS = ["first", "second", "third", "fourth", "fifth"]
STEP_WORDS = ["one", "two", "three", "four", "five"]
GREETINGS = ["Hi {name}.", "Hey team.", "Hello everyone.", "Hi {name}, thanks for the update.", "Good morning."]
SIGNOFFS = [["Thanks."], ["Thanks,", "{name}."], ["Talk", "soon."], ["Let", "me", "know", "if", "that", "works."], ["Best,", "{name}."]]
BLOCKS = [
    ["The budget review went well.", "We are about {num} percent under plan.", "{name} will send the final numbers on {day}."],
    ["The release is blocked on one bug.", "It only happens on the old laptops.", "I will look at it first thing on {day}."],
    ["On the hiring side, we met {num} candidates this week.", "{name} liked two of them.", "We should decide by {day}."],
    ["The customer called again about the invoice.", "They say the total is wrong.", "Can you check it with {name} before {day}?"],
    ["The new office opens next month.", "The desks arrive on {day}.", "{name} is handling the move."],
    ["I finished the first draft of the report.", "It is about {num} pages long.", "I would like your feedback by {day}."],
]
NEGATIVES = [
    "The first time I saw the second draft, I thought it was fine.", "One of the two options is much cheaper.",
    "We went to the third floor, then the second, and then back down.", "I came in second in the first race.",
    "First, let me say thank you for all the help.", "Step one of the plan was easy, but step two took all week.",
    "Number one on my list is sleep.", "Finally, I got the call back from {name}.", "Also, can you check the {thing}?",
    "We need milk, eggs, and bread from the store.", "There are three things I like about it, the price, the speed, and the battery.",
    "The second meeting with {name} on {day} went better than the first.", "I think the first half was good and the last half was long.",
    "Then {name} said that it was the fourth time this month.", "My first guess was {day}, but the invite says {num}.",
    "Next week is busy, and the week after that is worse.", "Both of the two teams said the other one was late.",
    "Please read the first paragraph and the last one.", "It was the first of many calls with {name}.",
]


def fill(text):
    """Fills the slots of a template and returns its words."""
    def pick(m):
        k = m.group(1)
        if k == "name":
            return random.choice(NAME_POOL)
        if k == "day":
            return random.choice(DAY_POOL)
        if k == "num":
            return random.choice(NUM_POOL)
        if k == "n":
            return random.choice(["two", "three", "four", "five"])
        return random.choice(SLOTS[k])
    return re.sub(r"\{(\w+)\}", pick, text).split()


def words_to_toks(words, brk="none", lower_first=False):
    """Clean words as tokens that stay as they are. Parakeet's own commas and
    full stops are the words' trailing marks."""
    toks = []
    for w in words:
        m = re.match(r"^(.*?)([,.?!]*)$", w)
        toks.append(Tok(m.group(1), m.group(2), (m.group(1), m.group(2))))
    if toks:
        toks[0].brk = brk
        if lower_first:
            toks[0].core = low(toks[0].core)
    return toks


def cue_toks(words):
    """Spoken cue words, all deleted. Parakeet writes "First, check": a comma after the cue."""
    return [Tok(w.rstrip(","), "," if w.endswith(",") else "") for w in words]


def action_item(brk, cue=None):
    words = fill(random.choice(ACTIONS))
    words[0] = cap(words[0])
    words[-1] += "."
    toks = words_to_toks(words, brk)
    if cue:
        # After a cue with a comma the recognizer writes the item in lowercase.
        toks[0].core = low(toks[0].core) if random.random() < 0.8 else toks[0].core
        return cue_toks(cue) + toks
    return toks


def grocery_item(brk):
    w = random.choice(GROCERIES).split()
    w[0] = cap(w[0])
    w[-1] += "."
    return words_to_toks(w, brk)


def bullet_list():
    n = random.choice([2, 3, 3, 4, 5])
    toks = []
    kind = random.choice(["intro", "intro", "cues", "groceries"])
    if kind == "groceries":
        toks += words_to_toks(random.choice([["Shopping", "list."], ["We", "need", "groceries."], ["For", "the", "store."]]))
        for _ in range(n):
            toks += grocery_item("bullet")
        return toks
    toks += words_to_toks(fill(random.choice(BULLET_INTROS)))
    for i in range(n):
        cue = None
        if kind == "cues" and i > 0:
            cue = random.choice(LAST_CUES if i == n - 1 else MIDDLE_CUES)
        toks += action_item("bullet", cue)
    return toks


def numbered_list(intro=None):
    n = random.choice([2, 3, 3, 4, 5])
    style = random.choice(["ordinal", "step", "number"])
    toks = []
    if intro or (intro is None and random.random() < 0.5):
        toks += words_to_toks(fill(random.choice(NUM_INTROS)))
    for i in range(n):
        if style == "ordinal":
            if i == n - 1 and n > 2 and random.random() < 0.4:
                cue = random.choice([["Finally,"], ["Last,"]])
            else:
                cue = [ORDINALS[i].capitalize() + ","]
        elif style == "step":
            cue = ["Step", STEP_WORDS[i] + ","]
        else:
            cue = ["Number", STEP_WORDS[i] + ","]
        toks += action_item("num", cue)
    return toks


def paragraphs(start_brk="none", count=None):
    """Topic blocks, each a paragraph, optionally with a greeting and a sign-off."""
    parts = []
    if random.random() < 0.6:
        parts.append(fill(random.choice(GREETINGS)))
    for block in random.sample(BLOCKS, count or random.choice([2, 2, 3])):
        parts.append(fill(" ".join(block)))
    if random.random() < 0.6:
        parts.append(fill(" ".join(random.choice(SIGNOFFS))))
    toks = []
    for p in parts:
        toks += words_to_toks(p, "para" if toks else "none")
    return toks


def list_message():
    """A greeting, a list, and a sign-off: paragraphs around a list."""
    toks = []
    if random.random() < 0.6:
        toks += words_to_toks(fill(random.choice(GREETINGS)))
    # After a greeting the list needs an intro: a paragraph break cannot sit on a list item.
    block = bullet_list() if random.random() < 0.5 else numbered_list(intro=bool(toks) or None)
    # The list's own first word (its intro or first item) starts a paragraph after a greeting.
    if toks:
        block[[i for i, t in enumerate(block) if t.target is not None][0]].brk = "para"
    toks += block
    if random.random() < 0.6:
        toks += words_to_toks(fill(" ".join(random.choice(SIGNOFFS))), "para")
    return toks


def negative():
    """Prose that mentions ordinals and lists but is none: every word stays `none`."""
    sents = [fill(random.choice(NEGATIVES)) for _ in range(random.choice([1, 1, 2]))]
    toks = []
    for s_ in sents:
        toks += words_to_toks(s_)
    return toks


def structure():
    """One structural example: a list, paragraphs, a list in a message, or a hard negative."""
    kind = random.choices(["bullet", "numbered", "paragraphs", "message", "negative"], weights=[3, 3, 3, 2, 3])[0]
    toks = {"bullet": bullet_list, "numbered": numbered_list, "paragraphs": paragraphs, "message": list_message, "negative": negative}[kind]()
    ops = [kind]
    if kind != "negative" or random.random() < 0.5:
        # Disfluencies inside items and paragraphs, mostly corrections.
        corrupt(toks, ops, always=kind in ("bullet", "numbered") and random.random() < 0.6,
                pool=[add_filler, add_phrase_filler, add_repeat, add_correction, add_correction, add_restart])
    return finish(toks, ops)


def parse_label(l):
    """(punct, case, break) of a keep label. A v2 label has no break."""
    parts = l.split("|")
    return parts[1], parts[2], parts[3] if len(parts) > 3 else "none"


def apply(words, labels):
    """What the app does with the tags, the same as `tidy::apply` in
    crates/yapp-core/src/tidy.rs. Used to check every example renders back to
    its clean text."""
    out, number = "", 0
    for w, l in zip(words, labels):
        if l == "D":
            continue
        p, c, brk = parse_label(l)
        m = re.match(r"^(.*?)([,.?!]*)$", w)
        core, trail = m.group(1), m.group(2)
        if brk == "none":
            out += " " if out else ""
        elif brk == "para":
            out += "\n\n" if out else ""
        elif brk == "bullet":
            out += ("\n" if out else "") + "- "
        else:
            number += 1
            out += ("\n" if out else "") + f"{number}. "
        if brk not in ("none", "num"):
            number = 0
        if c == "upper":
            core = cap(core)
        elif c == "lower":
            core = low(core)
        if p != "keep":
            trail = "" if p == "none" else p
        out += core + trail
    return out


def main():
    out, count = sys.argv[1], int(sys.argv[2])
    random.seed(int(sys.argv[3]) if len(sys.argv) > 3 else 0)
    share = float(sys.argv[4]) if len(sys.argv) > 4 else 0.3
    n = bad = 0
    # Structure share 1 needs no SODA download.
    source = iter(()) if share >= 1 else sentences(count * 2)
    with open(out, "w") as f:
        while n < count:
            if random.random() < share:
                ex = structure()
            else:
                words = next(source, None)
                if words is None:
                    break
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
    print(f"wrote {n}, dropped {bad}")


if __name__ == "__main__":
    main()
