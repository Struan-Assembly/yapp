#!/usr/bin/env bash
# Runs Tidy training from this machine with the DGX Spark doing the GPU work.
# Scoring and the upload happen here, so the Hugging Face login stays here.
#
#   bash training/tidy/remote.sh train     # copy scripts, build on the Spark, fetch, score here
#   bash training/tidy/remote.sh fetch     # after a dropped connection: wait, fetch, score here
#   bash training/tidy/remote.sh publish   # manifest, model card, one upload, from here
#
# The build runs in a tmux session ("yapp-tidy") on the Spark, so it keeps
# going if this machine disconnects; `fetch` picks it up again.
#
# Settings (environment, all optional):
#   HOST        the Spark's SSH name (default apollo)
#   RPY         Python on the Spark with torch and friends
#               (default ~/yapp-cleanup/venv/bin/python)
#   ROWS SHARE STRUCT LLM_MODEL LLM_CALLS BASE EPOCHS  passed to spark.sh build
#   WORK, FORCE as in spark.sh
set -euo pipefail

HOST=${HOST:-apollo}
RPY=${RPY:-'~/yapp-cleanup/venv/bin/python'}
RSRC=yapp-tidy-src
RWORK=.cache/yapp-work/tidy-v3
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORK=${WORK:-$HOME/.cache/yapp-work/tidy-v3}
export WORK

start() {
    if ssh "$HOST" 'tmux has-session -t yapp-tidy 2>/dev/null'; then
        echo "A build is already running on $HOST. Use: bash $0 fetch" >&2
        exit 1
    fi
    echo "== copying training/tidy to $HOST:~/$RSRC"
    tar -C "$ROOT" --exclude=__pycache__ -cz training/tidy crates/yapp-core/src/tidy.rs |
        ssh "$HOST" "rm -rf ~/$RSRC && mkdir -p ~/$RSRC ~/$RWORK && tar -xz -C ~/$RSRC && rm -f ~/$RWORK/build.done"
    {
        echo "cd ~/$RSRC"
        echo "export PY=$RPY"
        for v in ROWS SHARE STRUCT LLM_MODEL LLM_CALLS BASE EPOCHS; do
            if [ -n "${!v:-}" ]; then echo "export $v=$(printf %q "${!v}")"; fi
        done
        echo "bash training/tidy/spark.sh build 2>&1 | tee ~/$RWORK/build.log"
        echo "echo \${PIPESTATUS[0]} > ~/$RWORK/build.done"
    } | ssh "$HOST" "cat > ~/$RSRC/run.sh"
    echo "== starting the build on $HOST (tmux session yapp-tidy)"
    ssh "$HOST" "tmux new-session -d -s yapp-tidy 'bash ~/$RSRC/run.sh'"
}

wait_and_fetch() {
    echo "== following the build log on $HOST (Ctrl-C stops following, not the build)"
    ssh "$HOST" "tail -n 20 -F ~/$RWORK/build.log 2>/dev/null & t=\$!; while [ ! -e ~/$RWORK/build.done ]; do sleep 15; done; sleep 2; kill \$t; exit \$(cat ~/$RWORK/build.done)" || {
        echo "The build failed on $HOST. Log: $HOST:~/$RWORK/build.log" >&2
        exit 1
    }
    echo "== fetching the model to $WORK"
    mkdir -p "$WORK"
    rsync -a --delete "$HOST:$RWORK/v3/" "$WORK/v3/"
    rsync -a "$HOST:$RWORK/rows.txt" "$HOST:$RWORK/build.env" "$HOST:$RWORK/build.log" "$WORK/"
    cd "$ROOT"
    bash training/tidy/spark.sh score
    echo
    echo "If the scores look right: bash $0 publish"
}

case "${1:-}" in
    train) start; wait_and_fetch ;;
    fetch) wait_and_fetch ;;
    publish)
        cd "$ROOT"
        PY=python3 uv run --no-project --with huggingface_hub -- bash training/tidy/spark.sh publish
        ;;
    *) sed -n '2,11p' "$0"; exit 1 ;;
esac
