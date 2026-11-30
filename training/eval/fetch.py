"""Picks real speech clips with human transcripts for the end-to-end eval.

    uv run --no-project --with pyarrow python -I training/eval/fetch.py <out dir>

Downloads one test shard each of Earnings-22 (earnings calls, CC BY-SA 4.0:
company names, numbers, "uh" and repeats) and AMI headset mics (meetings,
CC BY 4.0), about 850 MB, into <out dir>/raw. Then it writes 15 clips of 5 to
20 s from each into <out dir>/clips, one Test lab folder per clip:
recording.wav, clip.json and ref.json. The same seed picks the same clips.

ref.json holds the human transcript word for word ("verbatim") and the text a
good dictation tool should produce ("clean"): fillers dropped and a word said
twice in a row kept once. Self-corrections stay in "clean", so judge those by
reading. Nothing here goes into git.
"""

import json
import random
import re
import sys
import urllib.request
from pathlib import Path

import pyarrow.parquet as pq

SHARDS = {
    "earnings": "https://huggingface.co/api/datasets/distil-whisper/earnings22/parquet/chunked/test/0.parquet",
    "ami": "https://huggingface.co/api/datasets/edinburghcstr/ami/parquet/ihm/test/0.parquet",
}
PER_SOURCE = 15
SEED = 7
FILLERS = {"uh", "um", "uhm", "umm", "er", "erm", "ah", "hmm", "mm", "mm-hmm", "uh-huh"}
MARKERS = re.compile(r"\b(uh|um|i mean|sorry|no wait|actually|you know)\b")


def words(text):
    return re.findall(r"[\w'’$%.\-]+", text.lower())


def bare(tok):
    return re.sub(r"[^\w'’-]", "", tok).strip("-").lower()


def clean(text):
    """Fillers dropped and immediate repeats of up to four words collapsed
    ("the- the", "all the all the"), keeping punctuation and case from the
    original."""
    out = [tok for tok in text.split() if bare(tok) not in FILLERS]
    changed = True
    while changed:
        changed = False
        for n in range(4, 0, -1):
            for i in range(len(out) - 2 * n + 1):
                a = [bare(t) for t in out[i : i + n]]
                if all(a) and a == [bare(t) for t in out[i + n : i + 2 * n]]:
                    del out[i : i + n]
                    changed = True
                    break
            if changed:
                break
    s = " ".join(out)
    s = re.sub(r"\s+([,.?!;])", r"\1", s)
    s = re.sub(r",\s*,", ",", s)
    s = re.sub(r"^[,\s]+", "", s)
    return s.strip()


def has_repeat(text):
    w = words(text)
    return any(a == b for a, b in zip(w, w[1:]))


def proper_nouns(text):
    # Capitalized words that do not start a sentence, plus digits.
    toks = text.split()
    caps = sum(1 for i, t in enumerate(toks) if i and t[:1].isupper() and toks[i - 1][-1:] not in ".?!" and t != "I")
    return caps + sum(1 for t in toks if any(c.isdigit() for c in t))


def rows(path, cols):
    t = pq.read_table(path, columns=cols)
    return t.to_pylist()


def pick(cands, rng):
    """Half with disfluencies or repeats, half with names, numbers and jargon,
    the rest at random."""
    rng.shuffle(cands)
    disfl = [c for c in cands if MARKERS.search(c["verbatim"].lower()) or has_repeat(c["verbatim"])]
    named = sorted((c for c in cands if c not in disfl[: PER_SOURCE // 2]), key=lambda c: -proper_nouns(c["verbatim"]))
    chosen = disfl[: PER_SOURCE // 2]
    for c in named:
        if len(chosen) >= PER_SOURCE:
            break
        if c not in chosen:
            chosen.append(c)
    return chosen


def main():
    out = Path(sys.argv[1])
    (out / "raw").mkdir(parents=True, exist_ok=True)
    for name, url in SHARDS.items():
        dest = out / "raw" / f"{name}.parquet"
        if not dest.exists():
            print("downloading", name)
            urllib.request.urlretrieve(url, dest)
    rng = random.Random(SEED)
    clips = out / "clips"
    clips.mkdir(exist_ok=True)

    cands = []
    for r in rows(out / "raw/earnings.parquet", ["file_id", "segment_id", "transcription", "start_ts", "end_ts"]):
        secs = float(r["end_ts"]) - float(r["start_ts"])
        text = r["transcription"].strip()
        if 5 <= secs <= 20 and "<" not in text and "[" not in text and len(words(text)) >= 8:
            cands.append({"id": f"earnings-{r['file_id']}-{r['segment_id']}", "verbatim": text, "key": (r["file_id"], r["segment_id"])})
    earn = pick(cands, rng)

    cands = []
    for r in rows(out / "raw/ami.parquet", ["audio_id", "text", "begin_time", "end_time"]):
        secs = float(r["end_time"]) - float(r["begin_time"])
        text = r["text"].strip()
        if 5 <= secs <= 20 and len(words(text)) >= 10:
            cands.append({"id": "ami-" + r["audio_id"][4:].lower(), "verbatim": text, "key": r["audio_id"]})
    ami = pick(cands, rng)

    want = {("earnings", c["key"]): c for c in earn} | {("ami", c["key"]): c for c in ami}
    t = pq.read_table(out / "raw/earnings.parquet", columns=["file_id", "segment_id", "audio"])
    for r in t.to_pylist():
        c = want.get(("earnings", (r["file_id"], r["segment_id"])))
        if c:
            write(clips, c, r["audio"]["bytes"])
    t = pq.read_table(out / "raw/ami.parquet", columns=["audio_id", "audio"])
    for r in t.to_pylist():
        c = want.get(("ami", r["audio_id"]))
        if c:
            write(clips, c, r["audio"]["bytes"])
    print(f"wrote {len(want)} clips to {clips}")


def write(clips, c, wav):
    d = clips / c["id"]
    d.mkdir(exist_ok=True)
    (d / "recording.wav").write_bytes(wav)
    ref = {"source": c["id"].split("-")[0], "verbatim": c["verbatim"], "clean": clean(c["verbatim"])}
    (d / "ref.json").write_text(json.dumps(ref, indent=1))
    (d / "clip.json").write_text(json.dumps({"expected": ref["clean"], "style": "sentences"}, indent=1))


if __name__ == "__main__":
    main()
