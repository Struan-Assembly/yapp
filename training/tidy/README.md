# Tidy model training

Builds the model at https://huggingface.co/struan-assembly/yapp-tidy. Needs a CUDA machine (trained on an NVIDIA DGX Spark).

Tidy v3 keeps the v2 job (delete fillers, repeats and false starts; fix punctuation and capitals) and adds structure. Each kept word has a label `K|<punct>|<case>|<break>`, with `break` one of `none`, `para` (a blank line before it), `bullet` (`- `) or `num` (`1. `, `2. `, counting from 1 again after any other break). The label space is 61 labels. The app reads the labels from the model's `config.json` and still runs v2 models (3-part labels) unchanged, so nothing in the app changes when the new model is published.

Labeling rules, the same in every generator (see the top of `gen.py`):
- A numbered list is two or more items, each opened by a spoken cue at a sentence start ("First,", "Step one,", "Number two,", "Finally,"). The cue words are deleted; the item's first word takes `num`.
- A bullet list is two or more sentences after an intro or after cues like "Also," "Next," "And finally,". The cues are deleted; each item's first word takes `bullet`.
- A paragraph break goes on the first word of a block after a topic shift (greeting, body, sign-off), never on the first kept word, and never on a list item.
- Prose that only mentions "first", "second", "one of the two" or a lone cue gets no break at all.

## Training on the DGX Spark (Tidy v3)

The short way, from the repo root on this machine, with the Spark (`apollo`) doing the GPU work and the scoring and upload done here:

```
bash training/tidy/remote.sh train     # copy scripts, build on the Spark in tmux, fetch the model, score here
bash training/tidy/remote.sh fetch     # only if the connection dropped: wait for the build, fetch, score
bash training/tidy/remote.sh publish   # manifest.json, model card with the scores, one upload from here
```

Or everything on the Spark, from the repo root there:

```
git pull
bash training/tidy/spark.sh train     # self-check, data, fine-tune, export, score v3 and the live v2 model
bash training/tidy/spark.sh publish   # manifest.json, model card with the scores, one upload
```

`train` works in `~/.cache/yapp-work/tidy-v3`, keeps generated data between runs, and ends with a table of v3 against v2 on all four test sets (misses in `scores/`). `publish` refuses when `handset.jsonl` scores below the live model (`FORCE=1` overrides), and needs a Hugging Face login with write access. The top of `spark.sh` lists its settings (Python, row counts, Ollama model, base model, epochs). The steps it runs are below.

Run from the repo root. Put data, models and runs under `~/.cache/yapp-work/`, not `/tmp`. Start with `python3 training/tidy/selfcheck.py` (no GPU, no downloads): it checks the generators, the aligner and both test sets before you spend GPU time.

1. Rule-based data, with 30% structure: `python3 training/tidy/gen.py data/train.jsonl 500000 1 0.3` (uses SODA for the prose). Structure only, no download: `... gen.py data/structure.jsonl 60000 2 1`.
2. LLM data with a local Ollama model, run once per model so the structural kinds are covered: `python3 training/tidy/llmgen.py data/llm.jsonl <calls> 3 qwen3.8:27b`. `llmgen.py` drops any example that adds, reorders or rewrites a word, or whose layout the labels cannot write.
3. Mix and train: `cat data/train.jsonl data/structure.jsonl data/llm.jsonl > data/mix.jsonl`, then `python3 training/tidy/train.py data/mix.jsonl runs/v3 answerdotai/ModernBERT-base 2`. fp32; DeBERTa-v3 diverged on this setup. It prints `word_acc`, `delete_precision`, `delete_recall`, `break_precision`, `break_recall` and `exact clean text`. A wrong break kind counts as wrong for both break scores.
4. Export: `python3 training/tidy/export.py runs/v3/model out/v3` writes the ONNX model with 8-bit block weights (plain dynamic int8 loses too much accuracy).
5. Score the exported model on both hand-written sets:
   - `cargo run --release -p yapp-core --example tidy -- out/v3 training/tidy/handset.jsonl`
   - `cargo run --release -p yapp-core --example tidy -- out/v3 training/tidy/structure-handset.jsonl`

   Each prints every miss (got and want, with `\n` visible), then break precision and recall, exact-match count and timing. Prefer high break precision: a wrong break changes the whole layout. Do not publish if `handset.jsonl` is worse than the model in use.

## Publishing

Upload `tagger.onnx`, `tokenizer.json`, `config.json` and a new `manifest.json` (file sizes and SHA-256) to the repo root of struan-assembly/yapp-tidy. Yapp picks up the change on its next start. No Yapp release is needed. Sizes in `manifest.json` must match the uploaded files. Until then the app keeps using the v2 model.

## Test sets

- `handset.jsonl`: written by hand, never trained on.
- `structure-handset.jsonl`: written by hand, never trained on. 50 cases: bullet lists, numbered lists, multi-paragraph messages, lists inside messages, lists with a correction inside an item, and prose that must stay unchanged. Rows are `{"in", "out"}` with `\n` in `out`.
- `llm-handset.jsonl`: held-out LLM examples.
- `laptop.jsonl`: cases from a real laptop test.

Keep any generated or LLM data out of these files, and never train on them.
