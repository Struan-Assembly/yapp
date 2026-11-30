# Third-party notices

## Speech model

Yapp downloads NVIDIA Parakeet TDT 0.6B v3
(https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), licensed under
Creative Commons Attribution 4.0 (CC BY 4.0,
https://creativecommons.org/licenses/by/4.0/). The ONNX export was produced
by Ilya Stupakov (https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx),
also under CC BY 4.0. The model files are redistributed unmodified from
https://huggingface.co/struan-assembly/yapp-parakeet-tdt-0.6b-v3.

## Tidy model

Yapp's tidy model (https://huggingface.co/struan-assembly/yapp-tidy) is
fine-tuned from ModernBERT-base by Answer.AI
(https://huggingface.co/answerdotai/ModernBERT-base), licensed under the
Apache License 2.0. Part of its training data is derived from SODA by the
Allen Institute for AI (https://huggingface.co/datasets/allenai/soda),
licensed under CC BY 4.0.

## Common words list

`crates/yapp-core/src/common_words.txt`, which keeps common words out of
copied-text steering, is derived from the same training text, including SODA
by the Allen Institute for AI (https://huggingface.co/datasets/allenai/soda),
licensed under CC BY 4.0.

## Libraries

Yapp is built with Tauri, ONNX Runtime (via the `ort` crate), cpal, React and
other open-source libraries. Their licenses are listed in each package's
metadata (`Cargo.lock`, `bun.lock`).

## Font

The Yapp wordmark is drawn from Bricolage Grotesque, licensed under the SIL
Open Font License 1.1.
