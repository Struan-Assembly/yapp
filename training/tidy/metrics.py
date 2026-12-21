# Scores for the tagger, on numpy arrays only so they can be checked without
# torch. `pred` and `lab` are label indexes per sub-token, -100 where not scored.
import numpy as np


def break_of(labels):
    """Per label index: 0 no break (and delete), 1 para, 2 bullet, 3 num."""
    kinds = {"para": 1, "bullet": 2, "num": 3}
    return np.array([kinds.get(l.split("|")[3], 0) if l.startswith("K|") and l.count("|") == 3 else 0 for l in labels])


def score(pred, lab, labels):
    pred, lab = np.asarray(pred), np.asarray(lab)
    m = lab != -100
    d = labels.index("D")
    tp = ((pred == d) & (lab == d) & m).sum()
    fp = ((pred == d) & (lab != d) & m).sum()
    fn = ((pred != d) & (lab == d) & m).sum()
    brk = break_of(labels)
    # -100 is masked before the lookup so it never indexes.
    safe_pred, safe_lab = np.where(m, pred, 0), np.where(m, lab, 0)
    pb, lb = brk[safe_pred] * m, brk[safe_lab] * m
    btp = ((pb == lb) & (lb > 0)).sum()
    return {
        "word_acc": (pred[m] == lab[m]).mean(),
        "delete_precision": tp / max(tp + fp, 1),
        "delete_recall": tp / max(tp + fn, 1),
        # A break counts only when the kind is right: a bullet is not a paragraph.
        "break_precision": btp / max((pb > 0).sum(), 1),
        "break_recall": btp / max((lb > 0).sum(), 1),
    }
