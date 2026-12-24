# Codixe

Codixe is the office suite from [Start Codex](https://github.com/start-codex). Cifra is the spreadsheet. The word processor, presentations, and the other applications will live in this same repository.

Copyright 2026 Start Codex. Licensed under [GPL-3.0](LICENSE).

## 0.1.1

The first release ships Cifra as a desktop application. You can type in cells, apply formatting, and move around the sheet. A formula is stored as text: `=1+1` is not calculated.

| System | File |
| --- | --- |
| macOS (Apple Silicon and Intel) | [cifra-macos.zip](https://github.com/start-codex/codixe/releases/download/v0.1.1/cifra-macos.zip) |
| Windows x64 | [cifra-windows-x86_64.zip](https://github.com/start-codex/codixe/releases/download/v0.1.1/cifra-windows-x86_64.zip) |
| Linux x64 | [cifra-linux-x86_64.tar.gz](https://github.com/start-codex/codixe/releases/download/v0.1.1/cifra-linux-x86_64.tar.gz) |

The binaries are unsigned. On macOS, if the system blocks the app, open it from the context menu or clear quarantine with `xattr -d com.apple.quarantine cifra`. On Linux the app needs glibc 2.35 or newer (Ubuntu 22.04 or newer), X11 (on Wayland, XWayland), Vulkan, xkbcommon, and fontconfig. On Debian and Ubuntu:

```sh
sudo apt-get install libxkbcommon0 libwayland-client0 libvulkan1 libxcb1 libfontconfig1 libfreetype6
```

## Build

Rust 1.85 or newer is required.

```sh
cargo run --release -p cifra
```

## Repository

The spreadsheet is in `crates/cifra`. Shared suite code is in `crates/shell`.
