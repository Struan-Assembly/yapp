# Tidy model training

Builds the model at https://huggingface.co/struan-assembly/yapp-tidy. Needs a CUDA machine (trained on an NVIDIA DGX Spark).

1. `gen.py data/train.jsonl 250000 <seed>` makes rule-based examples from SODA.
2. `llmgen.py data/llm.jsonl <calls> 3 qwen3.8:27b` makes examples with a local Ollama model. Hold some out for testing.
3. `train.py data/mix.jsonl runs/vN answerdotai/ModernBERT-base 2` fine-tunes in fp32. DeBERTa-v3 diverged on this setup.
4. `export.py runs/vN/model out/vN` writes the ONNX model with 8-bit block weights. Plain dynamic int8 loses too much accuracy.
5. `cargo run --release -p yapp-core --example tidy -- out/vN training/tidy/handset.jsonl` scores it.

To publish, upload `tagger.onnx`, `tokenizer.json`, `config.json` and a new `manifest.json` (file sizes and SHA-256) to the repo root. Yapp picks up the change on its next start. No Yapp release is needed.

Test sets:
- `handset.jsonl`: written by hand, never trained on.
- `llm-handset.jsonl`: held-out LLM examples.
- `laptop.jsonl`: cases from a real laptop test.
