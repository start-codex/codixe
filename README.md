# Codixe

Codixe es la suite de ofimática de [Start Codex](https://github.com/start-codex). Cifra es la hoja de cálculo. El procesador de texto, las presentaciones y las demás aplicaciones van a vivir en este mismo repositorio.

Copyright 2026 Start Codex. Licencia [GPL-3.0](LICENSE).

## 0.1.0

La primera versión publica Cifra como aplicación de escritorio. Se puede escribir en las celdas, dar formato y moverse por la hoja. Una fórmula se guarda como texto: `=1+1` no se calcula.

| Sistema | Archivo |
| --- | --- |
| macOS (Apple Silicon e Intel) | [cifra-macos.zip](https://github.com/start-codex/codice/releases/download/v0.1.0/cifra-macos.zip) |
| Windows x64 | [cifra-windows-x86_64.zip](https://github.com/start-codex/codice/releases/download/v0.1.0/cifra-windows-x86_64.zip) |
| Linux x64 | [cifra-linux-x86_64.tar.gz](https://github.com/start-codex/codice/releases/download/v0.1.0/cifra-linux-x86_64.tar.gz) |

Los binarios no están firmados. En macOS, si el sistema bloquea la app, se abre desde el menú contextual o se quita la cuarentena con `xattr -d com.apple.quarantine cifra`. En Linux hace falta X11 (en Wayland, XWayland) y las bibliotecas de Vulkan, xkbcommon y fontconfig. En Debian y Ubuntu:

```sh
sudo apt-get install libxkbcommon0 libwayland-client0 libvulkan1 libxcb1 libfontconfig1 libfreetype6
```

## Compilar

Hace falta Rust 1.85 o posterior.

```sh
cargo run --release -p cifra
```

## Repositorio

El código está en `crates/cifra` y lo común de la suite en `crates/shell`.
