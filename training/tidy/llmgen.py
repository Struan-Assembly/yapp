# Natural dictation examples from a local Ollama model, turned into tagger
# labels. The model writes what someone said (as Parakeet would write it) and
# the clean text. An example is kept only when the clean text is the spoken
# text with words deleted and punctuation or a first letter's case changed,
# because that is all the tagger can do. Tidy v3 adds structure: the clean
# text may also hold blank lines between paragraphs, "- " bullets and "1. "
# numbered items, written on the first word of each block, and the spoken
# cue words ("first,", "also,", "step one,") are deleted.
#
# usage: llmgen.py <out.jsonl> <calls> [workers]
import json, random, re, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, __file__.rsplit("/", 1)[0])
from gen import apply, cap, low

MODEL = sys.argv[4] if len(sys.argv) > 4 else "nemotron-3.5-lightning:30b-a3b"
URL = "http://localhost:11434/api/chat"

TOPICS = ["work email", "Slack message to a coworker", "text to a friend", "note to self", "bug report", "meeting follow-up",
          "calendar request", "shopping list", "customer support reply", "code review comment", "task for an assistant",
          "message to family", "travel plans", "doctor appointment", "project status update", "feedback on a design",
          "instructions for a contractor", "restaurant booking", "school or homework", "sales follow-up", "prompt for an AI chatbot",
          "terminal or git instruction said aloud", "reminder", "complaint", "thank-you note", "planning a party"]
KINDS = [
    "a self-correction where the speaker replaces a name, number, time, day, place or item (\"to Alex, sorry, to Jordan\", \"at 3, no wait, 4\", \"the blue one, I mean the red one\")",
    "a false start where the speaker abandons the first words and restarts differently (\"I was going to, I wanted to ask\", \"Can you, would you mind sending\")",
    "a repeated word or phrase (\"the, the report\", \"we need, we need to\")",
    "fillers like um, uh, er, you know, I mean, like, sort of, kind of, basically used as filler",
    "a restart of a whole clause after a hesitation",
    "no disfluency at all: clean speech that must stay unchanged, including words like 'like', 'actually', 'I mean', 'no', 'wait', 'sorry' used for real meaning",
    "a mix of two or three different disfluencies",
    "an intro sentence followed by a bullet list: the speaker says what is coming (\"a few things for the launch\") and then each item as its own sentence, joined by cues like \"also,\", \"next,\" and \"and finally,\". In the clean text each item is a line starting with \"- \"; the cue words are deleted",
    "numbered steps said with sequence cues (\"first, ... second, ... third, ...\" or \"step one, ... step two, ...\"). In the clean text each step is a line \"1. ...\", \"2. ...\"; the cue words are deleted; the step text keeps its own words",
    "a multi-paragraph update: a greeting, a body about one topic, then a different topic, then a sign-off. In the clean text the parts are separated by a blank line (\\n\\n); no word is added or removed",
    "a list where the speaker corrects themselves inside an item (\"call Sam on Tuesday, no wait, Thursday\"), with the list cues and the correction both deleted in the clean text and the list written as \"- \" or \"1. \" lines",
    "hard negative: ordinary prose that contains words like first, second, third, one of the two, finally, also, step one or a comma list (\"the first time I saw the second draft\", \"we need milk, eggs, and bread\"), which must NOT become a list or paragraphs: the clean text has no \"- \", no numbers and no blank line",
]

PROMPT = """Write {n} examples of what a person said when dictating a {topic}, written the way a speech recognizer writes it: with punctuation and capitals, disfluencies set off with commas or full stops. Each example should contain {kind}. Vary length from 5 to 60 words. Use realistic names, numbers (as digits when a recognizer would), products and places.

For each, also write the clean version: exactly the spoken words with the disfluent words deleted. You may only delete words, change punctuation, and change the capital of a word's first letter. Never add, reorder, reword or respell a word. If a corrected number or name replaces an earlier one, delete the earlier one and the correction phrase.

Good examples:
{{"said": "Can you send the, the invoice to Alex, sorry, to Jordan by Friday?", "clean": "Can you send the invoice to Jordan by Friday?"}}
{{"said": "I was going to, I wanted to ask if, um, you're free for lunch.", "clean": "I wanted to ask if you're free for lunch."}}
{{"said": "So, you know, the build failed again. Can you check it?", "clean": "So the build failed again. Can you check it?"}}
{{"said": "I like the new logo a lot, actually.", "clean": "I like the new logo a lot, actually."}}
Structure is allowed only when the kind asks for it, and only this way: a blank line between paragraphs, "- " before a bullet item, "1. " "2. " (counting from 1, in order) before a numbered item, each on its own line. A list has at least two items. A list or paragraph break goes only before a word that already starts a sentence. Spoken cue words (first, second, step one, also, next, and finally) may be deleted when they only introduce an item. Never add a word, and never reorder.
Structured example: {{"said": "I have three things for today. Check the logs. Also, update the docs. And finally, email Sam.", "clean": "I have three things for today.\\n- Check the logs.\\n- Update the docs.\\n- Email Sam."}}
Numbered example: {{"said": "To deploy, do this. First, build it. Second, um, run the tests. Third, push it.", "clean": "To deploy, do this.\\n1. Build it.\\n2. Run the tests.\\n3. Push it."}}
Never use brackets or markers like {{pause}}. Never delete words that carry meaning, such as please, thanks, or the end of a sentence.

Reply with JSON only: {{"examples": [{{"said": "...", "clean": "..."}}]}}"""

WORD = re.compile(r"^(.*?)([,.?!]*)$")


def split(w):
    m = WORD.match(w)
    return m.group(1), m.group(2)


def parse_clean(clean):
    """The words of structured clean text as (core, trail, break). Blank lines
    mean `para`, "- " `bullet`, "1. " `num`. None when the layout is one `apply`
    cannot write: a plain line inside a block, a list straight after a blank
    line, numbers out of order, or a stray marker."""
    out, number = [], 0
    if not clean.strip():
        return out
    paragraphs = re.split(r"\n[ \t]*\n", clean.replace("\r", "").strip())
    for pi, para in enumerate(paragraphs):
        for li, line in enumerate(l.strip() for l in para.split("\n")):
            if not line:
                return None
            bullet = re.match(r"^[-*] +(\S.*)$", line)
            num = re.match(r"^(\d+)\. +(\S.*)$", line)
            if bullet or num:
                if li == 0 and pi > 0:
                    return None
                if bullet:
                    brk, text, number = "bullet", bullet.group(1), 0
                else:
                    number += 1
                    if int(num.group(1)) != number:
                        return None
                    brk, text = "num", num.group(2)
            elif li == 0:
                brk, text, number = ("para" if pi > 0 else "none"), line, 0
            else:
                return None
            words = text.split()
            if re.match(r"^(\d+\.|[-*])$", words[0]):
                return None
            for k, w in enumerate(words):
                core, trail = split(w)
                out.append((core, trail, brk if k == 0 else "none"))
    # A list needs two items: the app drops a lone one, so it is never a target.
    run, kind = 0, None
    for brk in [b for _, _, b in out if b != "none"] + ["para"]:
        if brk == kind and brk in ("bullet", "num"):
            run += 1
            continue
        if kind in ("bullet", "num") and run < 2:
            return None
        kind, run = brk, 1
    return out


def normalise(clean):
    """Clean text with each line's spacing tidied and the line breaks kept."""
    lines = [" ".join(l.split()) for l in clean.replace("\r", "").strip().split("\n")]
    return "\n".join(lines)


def labels_for(said, clean):
    """Labels that turn `said` into `clean`, or None. Clean words are matched to
    spoken words from the end, so a repeat or false start keeps its last copy.
    A clean text that adds, reorders or rewrites a word, or whose layout the
    four-part labels cannot write, gives None."""
    s = [split(w) for w in said.split()]
    c = parse_clean(clean)
    if c is None or not s:
        return None
    keep = {}
    j = len(s) - 1
    for i in range(len(c) - 1, -1, -1):
        while j >= 0 and s[j][0].lower() != c[i][0].lower():
            j -= 1
        if j < 0:
            return None
        keep[j] = c[i]
        j -= 1
    out = []
    for k, (core, trail) in enumerate(s):
        if k not in keep:
            out.append("D")
            continue
        tc, tt, brk = keep[k]
        p = "keep" if trail == tt else ("none" if tt == "" else tt)
        if p not in ("keep", "none", ",", ".", "?"):
            return None
        if core == tc:
            c_ = "keep"
        elif cap(core) == tc:
            c_ = "upper"
        elif low(core) == tc:
            c_ = "lower"
        else:
            return None
        out.append(f"K|{p}|{c_}|{brk}")
    return out


FILLER_WORDS = {"um", "uh", "er", "erm", "hmm", "ah", "like", "you", "know", "i", "mean", "sort", "of", "kind", "basically", "so", "well", "actually"}


def plausible(said, labels):
    """Rejects examples where the model deleted meaning instead of disfluency:
    unpunctuated text, a deleted run at the end that is not filler, or a long
    deleted run."""
    if not re.search(r"[.?!]$", said) or "," not in said and "." not in said[:-1] and "D" in labels:
        return False
    words = said.split()
    i = 0
    while i < len(labels):
        if labels[i] != "D":
            i += 1
            continue
        j = i
        while j < len(labels) and labels[j] == "D":
            j += 1
        run = [split(w)[0].lower() for w in words[i:j]]
        if j - i > 7:
            return False
        if j == len(labels) and not all(w in FILLER_WORDS for w in run):
            return False
        i = j
    return True


def call(seed):
    rnd = random.Random(seed)
    body = {"model": MODEL, "stream": False, "think": False if not MODEL.startswith("gpt-oss") else "low",
            "options": {"temperature": 0.9, "seed": seed},
            "messages": [{"role": "user", "content": PROMPT.format(n=8, topic=rnd.choice(TOPICS), kind=rnd.choice(KINDS))}]}
    req = urllib.request.Request(URL, json.dumps(body).encode(), {"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=300) as r:
            content = json.loads(r.read())["message"]["content"]
        content = content[content.find("{"):content.rfind("}") + 1]
        return json.loads(content).get("examples", [])
    except Exception as e:
        print("call failed:", e, file=sys.stderr)
        return []


def main():
    out, calls = sys.argv[1], int(sys.argv[2])
    workers = int(sys.argv[3]) if len(sys.argv) > 3 else 4
    kept = dropped = 0
    with open(out, "a") as f, ThreadPoolExecutor(workers) as pool:
        for exs in pool.map(call, range(calls)):
            for ex in exs:
                said, clean = str(ex.get("said", "")).strip(), normalise(str(ex.get("clean", "")))
                if not said or "\n" in said:
                    continue
                labels = labels_for(said, clean)
                words = said.split()
                if labels is None or apply(words, labels) != clean or not plausible(said, labels):
                    dropped += 1
                    continue
                f.write(json.dumps({"words": words, "labels": labels, "target": clean, "ops": ["llm"]}) + "\n")
                kept += 1
            f.flush()
    print(f"kept {kept}, dropped {dropped}")


if __name__ == "__main__":
    main()
