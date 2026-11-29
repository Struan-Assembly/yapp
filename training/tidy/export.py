# Exports a trained tagger to the files Yapp downloads: tagger.onnx (8-bit
# weights with int8 compute, int8 embeddings), tokenizer.json, config.json.
#
# usage: export.py <trained model dir> <out dir>
import os, shutil, sys

import onnx
import torch
from onnxruntime.quantization import QuantType, quantize_dynamic
from onnxruntime.quantization.matmul_nbits_quantizer import MatMulNBitsQuantizer
from transformers import AutoModelForTokenClassification, AutoTokenizer

src, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
tok = AutoTokenizer.from_pretrained(src)
model = AutoModelForTokenClassification.from_pretrained(src).eval()
enc = tok("one two three".split(), is_split_into_words=True, return_tensors="pt")
fp32 = os.path.join(out, "tagger_fp32.onnx")
torch.onnx.export(model, (enc["input_ids"], enc["attention_mask"]), fp32, input_names=["input_ids", "attention_mask"],
                  output_names=["logits"], dynamic_axes={"input_ids": {1: "n"}, "attention_mask": {1: "n"}, "logits": {1: "n"}},
                  opset_version=17, dynamo=False)
# Weight-only 8-bit: dynamic int8 of whole activations cost 20 of 100 test
# lines; 8-bit weights in blocks of 32 with int8 compute cost 1.
q = MatMulNBitsQuantizer(onnx.load(fp32), bits=8, block_size=32, is_symmetric=True, accuracy_level=4)
q.process()
nb = os.path.join(out, "tagger_nb8.onnx")
q.model.save_model_to_file(nb, use_external_data_format=False)
quantize_dynamic(nb, os.path.join(out, "tagger.onnx"), op_types_to_quantize=["Gather"], weight_type=QuantType.QInt8)
os.remove(fp32)
os.remove(nb)
tok.save_pretrained(out)
shutil.copy(os.path.join(src, "config.json"), out)
for f in os.listdir(out):
    if f not in ("tagger.onnx", "tokenizer.json", "config.json", "README.md"):
        os.remove(os.path.join(out, f))
for f in sorted(os.listdir(out)):
    print(f, os.path.getsize(os.path.join(out, f)))
