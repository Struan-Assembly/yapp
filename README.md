# Yapp

Push-to-talk speech to text for macOS and Windows. Hold your shortcut, speak,
release, and the text is pasted where your cursor is. Speech recognition runs
on your computer.

## Layout

- `crates/yapp-core`: speech engine (Parakeet via ONNX Runtime), resampling,
  silence trimming. No UI dependencies, so it builds and tests anywhere.
- `src-tauri`: the desktop app: global hotkey, microphone, paste, tray,
  overlay, settings, model download.
- `src`: settings window and recording overlay (React).

## Develop

Requires Rust, Bun, and on macOS the Xcode command line tools.

```sh
bun install
bun tauri dev
```

Test the engine on a WAV file:

```sh
cargo run --release -p yapp-core --example transcribe -- <model dir> <file.wav>
```

## Build

Run the **Build** workflow in GitHub Actions. Installers are attached to a
draft release.
