# Tidy model training

How the tidy model (`crates/yapp-core/src/tidy.rs`, published at
https://huggingface.co/struan-assembly/yapp-tidy) is built. Trained on an
NVIDIA DGX Spark; any CUDA machine works.

1. `gen.py data/train.jsonl 250000 2`: clean turns from SODA with disfluencies
   added by rule, labelled per word.
2. `llmgen.py data/llm.jsonl <calls> 3 qwen3.8:27b`: natural examples from a
   local Ollama model, kept only when reachable by deletion and punctuation
   fixes. Hold some out as a test set.
3. `train.py data/mix.jsonl runs/vN answerdotai/ModernBERT-base 2`: fine-tune
   (fp32; DeBERTa-v3 diverged to NaN on this stack).
4. `export.py runs/vN/model out/vN`: ONNX with 8-bit block weights and int8
   compute. Plain dynamic int8 lost 20 of 100 test lines; this loses 1.
5. Score with `cargo run --release -p yapp-core --example tidy -- out/vN training/tidy/handset.jsonl`.

`handset.jsonl` is written by hand and never trained on. `llm-handset.jsonl`
is held-out LLM output. v1 (published): 93/100 and 46/60, about 25 ms per
dictation on a 2.1 GHz Intel Xeon with 4 threads (not measured on a laptop).
