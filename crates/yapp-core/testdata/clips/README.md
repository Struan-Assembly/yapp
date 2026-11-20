# Test clips

Each folder is one test case: `recording.wav` (what the microphone delivered) and
`clip.json` with `expected`, the words actually said. An empty `expected` means the
clip must come back as no speech.

Run them through the full pipeline with the speech model:

    cargo run --release -p yapp-core --example lab -- <model dir> crates/yapp-core/testdata/clips

The same runner reads a folder saved by Yapp's Test lab. `cargo test -p yapp-core`
checks the silence trim on these clips without the model.

The speech is John F. Kennedy's 1961 inaugural address, a US government work in the
public domain. The other conditions are made from it: attenuated, mixed with noise,
or resampled to 8 kHz.
