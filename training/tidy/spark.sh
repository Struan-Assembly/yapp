#!/usr/bin/env bash
# Trains, scores and publishes Tidy v3 on the DGX Spark. Two steps, so nothing
# reaches users until you have read the scores:
#
#   bash training/tidy/spark.sh train     # data, fine-tune, export, score v3 and v2
#   bash training/tidy/spark.sh publish   # manifest, model card, one upload
#
# train is build (Python and the GPU only) then score (needs Rust). To run
# from another machine, with only build on the Spark, use remote.sh.
#
# Settings (environment, all optional):
#   PY          Python with torch, transformers, datasets, onnx, onnxruntime,
#               huggingface_hub (default python3)
#   WORK        work folder (default ~/.cache/yapp-work/tidy-v3)
#   ROWS        rule-based rows from SODA (default 500000)
#   SHARE       share of those rows with structure (default 0.3)
#   STRUCT      structure-only rows (default 60000)
#   LLM_MODEL   local Ollama model for llmgen.py (default qwen3.8:27b)
#   LLM_CALLS   llmgen.py calls; 0 skips LLM data (default 400)
#   BASE        base model (default answerdotai/ModernBERT-base)
#   EPOCHS      default 2
#   FORCE=1     publish even when handset.jsonl scores below the live model
# publish needs a Hugging Face login with write access to the repo
# (`hf auth login`, or HF_TOKEN set).
set -euo pipefail

REPO_ID=struan-assembly/yapp-tidy
LIVE=https://huggingface.co/$REPO_ID/resolve/main
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$ROOT/training/tidy
PY=${PY:-python3}
WORK=${WORK:-$HOME/.cache/yapp-work/tidy-v3}
SETS="handset structure-handset llm-handset laptop"

say() { printf '\n== %s\n' "$*"; }

score() { # <model dir> <set> -> writes $WORK/scores/<name>-<set>.txt
    local name; name=$(basename "$1")
    cargo run --quiet --release -p yapp-core --example tidy -- "$1" "$T/$2.jsonl" >"$WORK/scores/$name-$2.txt"
}

# "right total ms precision recall" from one score file.
summary() {
    local f=$1
    local r b
    r=$(grep -E '^[0-9]+/[0-9]+ right' "$f" | tail -1)
    b=$(grep -E '^breaks: ' "$f" | tail -1)
    printf '%s %s %s %s %s\n' \
        "$(sed -E 's#^([0-9]+)/.*#\1#' <<<"$r")" \
        "$(sed -E 's#^[0-9]+/([0-9]+) .*#\1#' <<<"$r")" \
        "$(sed -E 's#.*right, ([0-9.]+) ms average.*#\1#' <<<"$r")" \
        "$(sed -E 's#.*precision ([^,]+), recall ([^ ]+) .*#\1#' <<<"$b")" \
        "$(sed -E 's#.*precision ([^,]+), recall ([^ ]+) .*#\2#' <<<"$b")"
}

table() { # scores table comparing v3 with the live v2 model
    echo "| Test set | Lines | v3 right | v2 right | v3 break precision | v3 break recall |"
    echo "|---|---|---|---|---|---|"
    for s in $SETS; do
        read -r r3 n _ p3 c3 < <(summary "$WORK/scores/v3-$s.txt")
        read -r r2 _ _ _ _ < <(summary "$WORK/scores/v2-$s.txt")
        echo "| $s | $n | $r3 | $r2 | $p3 | $c3 |"
    done
}

build() {
    mkdir -p "$WORK/data" "$WORK/scores"
    cd "$ROOT"

    say "self-check (no GPU)"
    "$PY" "$T/selfcheck.py"

    say "rule-based data"
    [ -s "$WORK/data/train.jsonl" ] || "$PY" "$T/gen.py" "$WORK/data/train.jsonl" "${ROWS:-500000}" 1 "${SHARE:-0.3}"
    [ -s "$WORK/data/structure.jsonl" ] || "$PY" "$T/gen.py" "$WORK/data/structure.jsonl" "${STRUCT:-60000}" 2 1

    touch "$WORK/data/llm.jsonl"
    if [ "${LLM_CALLS:-400}" -gt 0 ] && [ ! -s "$WORK/data/llm.jsonl" ]; then
        say "LLM data with ${LLM_MODEL:-qwen3.8:27b} (Ollama must be running)"
        "$PY" "$T/llmgen.py" "$WORK/data/llm.jsonl" "${LLM_CALLS:-400}" 3 "${LLM_MODEL:-qwen3.8:27b}"
    fi
    cat "$WORK/data/train.jsonl" "$WORK/data/structure.jsonl" "$WORK/data/llm.jsonl" >"$WORK/data/mix.jsonl"
    wc -l <"$WORK/data/mix.jsonl" >"$WORK/rows.txt"
    printf 'BASE=%q\nEPOCHS=%q\n' "${BASE:-answerdotai/ModernBERT-base}" "${EPOCHS:-2}" >"$WORK/build.env"
    echo "training rows: $(cat "$WORK/rows.txt")"

    say "fine-tune"
    "$PY" "$T/train.py" "$WORK/data/mix.jsonl" "$WORK/run" "${BASE:-answerdotai/ModernBERT-base}" "${EPOCHS:-2}" | tee "$WORK/train.log"

    say "export"
    rm -rf "$WORK/v3"
    "$PY" "$T/export.py" "$WORK/run/model" "$WORK/v3"
}

score_all() {
    mkdir -p "$WORK/scores"
    cd "$ROOT"
    say "live v2 model for comparison"
    mkdir -p "$WORK/v2"
    for f in tagger.onnx tokenizer.json config.json; do
        [ -s "$WORK/v2/$f" ] || curl -fL --retry 3 -o "$WORK/v2/$f" "$LIVE/$f"
    done

    say "score"
    for s in $SETS; do score "$WORK/v3" "$s"; score "$WORK/v2" "$s"; done
    table | tee "$WORK/scores/table.md"
    echo
    echo "Misses: $WORK/scores/v3-<set>.txt. If the scores look right: bash $0 publish"
}

card() { # model card for the repo root, with this run's scores
    local rows ms cpu
    rows=$(cat "$WORK/rows.txt")
    # The settings the model was built with, which may have been on another machine.
    [ -s "$WORK/build.env" ] && . "$WORK/build.env"
    cpu=$(grep -m1 'model name' /proc/cpuinfo 2>/dev/null | sed 's/.*: //' || true)
    [ -n "$cpu" ] || cpu=$(sysctl -n machdep.cpu.brand_string 2>/dev/null || echo unknown)
    read -r _ _ ms _ _ < <(summary "$WORK/scores/v3-handset.txt")
    cat <<EOF
---
license: apache-2.0
base_model: ${BASE:-answerdotai/ModernBERT-base}
language:
- en
pipeline_tag: token-classification
tags:
- onnx
- speech-to-text
- disfluency
---

# Yapp Tidy

Cleans up dictated text. It removes false starts, repeated words, fillers and the wrong half of a self-correction, and lays out spoken lists and paragraphs.

| Speech recognizer output | Yapp Tidy |
|---|---|
| Um, so I think we should meet on Tuesday, no wait, Thursday at 3. | So I think we should meet on Thursday at 3. |
| Send it to Alex, sorry, to Jordan. | Send it to Jordan. |
| Can you send me the, the deck before the call? | Can you send me the deck before the call? |

It labels each word instead of generating text: delete it, or keep it and fix its punctuation, its capital letter and the break before it. It can't add or change words.

Built for [Yapp](https://github.com/Struan-Assembly), an offline push-to-talk dictation app, where it runs after [Parakeet TDT 0.6B v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3).

## Labels

Labels are \`D\` (delete) or \`K|<punct>|<case>|<break>\`. \`punct\` is \`keep\`, \`none\`, \`,\`, \`.\` or \`?\`. \`case\` is \`keep\`, \`upper\` or \`lower\`. \`break\` is \`none\`, \`para\` (a blank line before the word), \`bullet\` (a new line and \`- \`) or \`num\` (a new line and \`1. \`, \`2. \`, counting from 1 again after any other break). Each word's label comes from its first token. Spoken list cues ("First,", "Also,", "And finally,") are deleted, since the marker replaces them.

Yapp makes the model more cautious. It deletes a word only when the model gives deletion at least 0.8 probability, and adds a break only when the labels with that break sum to at least 0.8. A deleted run must end in punctuation or a correction phrase ("sorry", "I mean", "no wait"), be only fillers, or be repeated right after it. A list needs two or more items. The scores below include these rules.

## Results

A line counts as right only when the output matches the expected text exactly. v2 is the previous version of this model. Break precision and recall count a wrong break kind as wrong.

$(table)

Average time per dictation on the scoring machine's CPU ($cpu): $ms ms.

## Limits

- English only.
- Input should be punctuated, as speech recognizers write it. It leaves unpunctuated text mostly alone.
- It doesn't rewrite grammar or restructure sentences.
- "Like" and "basically" are ambiguous, and it sometimes removes one that was meant.

## Files

- \`tagger.onnx\`: the model, with 8-bit block-quantized weights.
- \`tokenizer.json\`: the ModernBERT tokenizer.
- \`config.json\`: the config, with label names in \`id2label\`.
- \`manifest.json\`: file sizes and SHA-256 hashes.

## Training

Fine-tuned from [ModernBERT-base](https://huggingface.co/answerdotai/ModernBERT-base) for ${EPOCHS:-2} epochs on $rows rows: conversational turns from [SODA](https://huggingface.co/datasets/allenai/soda) with disfluencies, lists and paragraphs added by rule, and dictation examples written by a local LLM.

## License

Apache 2.0. Training data from SODA is CC BY 4.0.
EOF
}

publish() {
    [ -s "$WORK/scores/v3-handset.txt" ] || { echo "run 'train' first" >&2; exit 1; }
    read -r r3 _ _ _ _ < <(summary "$WORK/scores/v3-handset.txt")
    read -r r2 _ _ _ _ < <(summary "$WORK/scores/v2-handset.txt")
    if [ "$r3" -lt "$r2" ] && [ "${FORCE:-0}" != 1 ]; then
        echo "handset.jsonl: v3 $r3 right, live v2 $r2. Not publishing (FORCE=1 overrides)." >&2
        exit 1
    fi
    card >"$WORK/v3/README.md"
    "$PY" - "$WORK/v3" <<'EOF'
import hashlib, json, os, sys
d = sys.argv[1]
files = []
for name in ("tagger.onnx", "tokenizer.json", "config.json"):
    p = os.path.join(d, name)
    files.append({"name": name, "size": os.path.getsize(p),
                  "sha256": hashlib.sha256(open(p, "rb").read()).hexdigest()})
with open(os.path.join(d, "manifest.json"), "w") as f:
    json.dump({"files": files}, f, indent=2)
    f.write("\n")
print(json.dumps({"files": files}, indent=2))
EOF
    say "uploading to $REPO_ID in one commit"
    "$PY" - "$WORK/v3" "$REPO_ID" <<'EOF'
import sys
from huggingface_hub import HfApi
d, repo = sys.argv[1], sys.argv[2]
HfApi().upload_folder(repo_id=repo, folder_path=d, commit_message="Tidy v3: lists and paragraphs",
                      allow_patterns=["tagger.onnx", "tokenizer.json", "config.json", "manifest.json", "README.md"])
EOF
    echo "Published. Yapp offers the update in Settings on its next start."
}

case "${1:-}" in
    train) build; score_all ;;
    build) build ;;
    score) score_all ;;
    publish) publish ;;
    *) sed -n '2,11p' "$0"; exit 1 ;;
esac
