# Trains the cleanup tagger: one label per input word (delete, or keep with a
# punctuation and case fix), predicted on the word's first sub-token.
#
# usage: train.py <data.jsonl> <out dir> [base model] [epochs]
import json, sys, random

import numpy as np
import torch
from transformers import (AutoTokenizer, AutoModelForTokenClassification, Trainer,
                          TrainingArguments, DataCollatorForTokenClassification)

sys.path.insert(0, __file__.rsplit("/", 1)[0])
from gen import LABELS, apply

data, out = sys.argv[1], sys.argv[2]
base = sys.argv[3] if len(sys.argv) > 3 else "microsoft/deberta-v3-small"
epochs = float(sys.argv[4]) if len(sys.argv) > 4 else 2
L2I = {l: i for i, l in enumerate(LABELS)}

rows = [json.loads(l) for l in open(data)]
random.seed(0)
random.shuffle(rows)
n_eval = min(2000, len(rows) // 20)
eval_rows, train_rows = rows[:n_eval], rows[n_eval:]

tok = AutoTokenizer.from_pretrained(base)


def encode(r):
    enc = tok(r["words"], is_split_into_words=True, truncation=True, max_length=256)
    labels, prev = [], None
    for w in enc.word_ids():
        labels.append(-100 if w is None or w == prev else L2I[r["labels"][w]])
        prev = w
    enc["labels"] = labels
    return enc


class DS(torch.utils.data.Dataset):
    def __init__(self, rows):
        self.items = [encode(r) for r in rows]

    def __len__(self):
        return len(self.items)

    def __getitem__(self, i):
        return self.items[i]


model = AutoModelForTokenClassification.from_pretrained(
    base, num_labels=len(LABELS), id2label=dict(enumerate(LABELS)), label2id=L2I)


def metrics(p):
    pred = p.predictions.argmax(-1)
    lab = p.label_ids
    m = lab != -100
    acc = (pred[m] == lab[m]).mean()
    d = L2I["D"]
    tp = ((pred == d) & (lab == d) & m).sum()
    fp = ((pred == d) & (lab != d) & m).sum()
    fn = ((pred != d) & (lab == d) & m).sum()
    return {"word_acc": acc, "delete_precision": tp / max(tp + fp, 1), "delete_recall": tp / max(tp + fn, 1)}


args = TrainingArguments(
    output_dir=out, per_device_train_batch_size=64, per_device_eval_batch_size=128,
    learning_rate=3e-5, num_train_epochs=epochs, warmup_steps=300, weight_decay=0.01,
    eval_strategy="steps", eval_steps=1000, save_strategy="no", logging_steps=200,
    bf16=False, tf32=torch.cuda.is_available(), report_to=[], dataloader_num_workers=2,
)
trainer = Trainer(model=model, args=args, train_dataset=DS(train_rows), eval_dataset=DS(eval_rows),
                  data_collator=DataCollatorForTokenClassification(tok), compute_metrics=metrics)
trainer.train()
print(trainer.evaluate())
trainer.save_model(out + "/model")
tok.save_pretrained(out + "/model")

# Whole-dictation check: how many held-out examples render exactly to the clean text.
model.eval()
exact = 0
for r in eval_rows:
    enc = tok(r["words"], is_split_into_words=True, truncation=True, max_length=256, return_tensors="pt").to(model.device)
    with torch.no_grad():
        logits = model(**enc).logits[0]
    pred, prev = [], None
    for i, w in enumerate(enc.word_ids()):
        if w is not None and w != prev:
            pred.append(LABELS[int(logits[i].argmax())])
        prev = w
    exact += apply(r["words"], pred) == r["target"]
print(f"exact clean text: {exact}/{len(eval_rows)} = {exact / len(eval_rows):.1%}")
