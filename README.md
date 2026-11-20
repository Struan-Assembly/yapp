# Yapp

Push-to-talk speech to text for macOS and Windows. Hold your shortcut, speak,
release, and the text is pasted where your cursor is. Speech recognition runs
on your computer.

## Install

Download the latest release from
[Releases](https://github.com/Struan-Assembly/yapp/releases). Yapp isn't
signed.

- **macOS:** open the `.dmg`, drag Yapp to Applications, then run this once
  so macOS will open it:

  ```sh
  xattr -dr com.apple.quarantine /Applications/Yapp.app
  ```

- **Windows:** quit Yapp from the tray if it's running, then run
  `Yapp_<version>_x64-setup.exe`. If SmartScreen warns, choose More info, then
  Run anyway.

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

## Release

The version lives in `package.json`. The Loops release runs
`npm version minor --git-tag-version=true`, which commits and tags
`v<version>`. The pushed tag builds macOS and Windows and publishes Release
"Yapp <version>". Running the **Build** workflow by hand makes a draft test
build instead.
