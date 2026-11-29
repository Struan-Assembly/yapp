#!/usr/bin/env bash
# Run Rust build commands against the shared CARGO_TARGET_DIR without reusing
# another checkout's build of yapp-core or yapp.
#
# Usage: bash .loops/rust.sh "<command>" ["<command>" ...]
# Each argument is a shell command; they run in order and the first failure
# stops the run with its exit code.
#
# Cargo decides whether a path crate is fresh by comparing source file times
# with its last build, and build names do not depend on the checkout folder.
# So a checkout whose files are older than another checkout's last build would
# reuse that build. Under a lock only one run per machine can hold, this reads
# a marker in the target folder naming the checkout that last built there.
# When the marker is missing or names another checkout, every tracked file of
# the workspace members gets the current time, so Cargo rebuilds them from this
# checkout. Dependencies stay compiled. The lock is a kernel flock taken by
# perl (macOS has no flock command), held by this process and its children
# until the run ends, and released by the OS on any exit.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${CARGO_TARGET_DIR:?rust.sh needs CARGO_TARGET_DIR}"
mkdir -p "$CARGO_TARGET_DIR"
lock="$CARGO_TARGET_DIR/.yapp-rust.lock"
marker="$CARGO_TARGET_DIR/.yapp-checkout"
here=$(pwd -P)

if [ -z "${YAPP_RUST_LOCKED:-}" ]; then
  export YAPP_RUST_LOCKED="$lock"
  # $^F = 255 keeps the lock's descriptor open across exec, so the bash below
  # and Cargo hold it.
  exec perl -e '
    use Fcntl qw(:flock O_RDWR O_CREAT);
    $| = 1;
    $^F = 255;
    my $file = shift;
    sysopen(my $h, $file, O_RDWR | O_CREAT) or die "rust.sh: cannot open $file: $!\n";
    unless (flock($h, LOCK_EX | LOCK_NB)) {
      my $holder = do { local $/; <$h> } // "";
      chomp $holder;
      print "rust.sh: waiting for the lock, held by $holder\n";
      flock($h, LOCK_EX) or die "rust.sh: lock failed: $!\n";
      print "rust.sh: lock taken after waiting\n";
    }
    truncate($h, 0); seek($h, 0, 0);
    syswrite($h, "pid $$ in $ARGV[0]\n");
    shift;
    exec @ARGV or die "rust.sh: exec failed: $!\n";
  ' "$lock" "$here" bash "$0" "$@"
fi

last=$(cat "$marker" 2>/dev/null || true)
if [ -z "$last" ]; then
  reason="marker missing"
elif [ "$last" != "$here" ]; then
  reason="last build was $last"
else
  reason=""
fi

if [ -n "$reason" ]; then
  git ls-files -z -- crates src-tauri Cargo.toml | xargs -0 touch --
  echo "rust.sh: touched workspace sources ($reason)"
else
  echo "rust.sh: sources not touched (same checkout)"
fi
# Written before Cargo runs, so a failed or cancelled run still names the
# checkout whose file times Cargo last saw.
printf '%s\n' "$here" > "$marker"

for cmd in "$@"; do
  bash -c "$cmd"
done
