# Natural dictation examples from a local Ollama model, turned into tagger
# labels. The model writes what someone said (as Parakeet would write it) and
# the clean text. An example is kept only when the clean text is the spoken
# text with words deleted and punctuation or a first letter's case changed,
# because that is all the tagger can do.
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
]

PROMPT = """Write {n} examples of what a person said when dictating a {topic}, written the way a speech recognizer writes it: with punctuation and capitals, disfluencies set off with commas or full stops. Each example should contain {kind}. Vary length from 5 to 60 words. Use realistic names, numbers (as digits when a recognizer would), products and places.

For each, also write the clean version: exactly the spoken words with the disfluent words deleted. You may only delete words, change punctuation, and change the capital of a word's first letter. Never add, reorder, reword or respell a word. If a corrected number or name replaces an earlier one, delete the earlier one and the correction phrase.

Good examples:
{{"said": "Can you send the, the invoice to Alex, sorry, to Jordan by Friday?", "clean": "Can you send the invoice to Jordan by Friday?"}}
{{"said": "I was going to, I wanted to ask if, um, you're free for lunch.", "clean": "I wanted to ask if you're free for lunch."}}
{{"said": "So, you know, the build failed again. Can you check it?", "clean": "So the build failed again. Can you check it?"}}
{{"said": "I like the new logo a lot, actually.", "clean": "I like the new logo a lot, actually."}}
Never use brackets or markers like {{pause}}. Never delete words that carry meaning, such as please, thanks, or the end of a sentence.

Reply with JSON only: {{"examples": [{{"said": "...", "clean": "..."}}]}}"""

WORD = re.compile(r"^(.*?)([,.?!]*)$")


def split(w):
    m = WORD.match(w)
    return m.group(1), m.group(2)


def labels_for(said, clean):
    """Labels that turn `said` into `clean`, or None. Clean words are matched to
    spoken words from the end, so a repeat or false start keeps its last copy."""
    s = [split(w) for w in said.split()]
    c = [split(w) for w in clean.split()]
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
        tc, tt = keep[k]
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
        out.append(f"K|{p}|{c_}")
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
                said, clean = str(ex.get("said", "")).strip(), str(ex.get("clean", "")).strip()
                if not said:
                    continue
                labels = labels_for(said, clean)
                words = said.split()
                if labels is None or apply(words, labels) != " ".join(clean.split()) or not plausible(said, labels):
                    dropped += 1
                    continue
                f.write(json.dumps({"words": words, "labels": labels, "target": " ".join(clean.split()), "ops": ["llm"]}) + "\n")
                kept += 1
            f.flush()
    print(f"kept {kept}, dropped {dropped}")


if __name__ == "__main__":
    main()
