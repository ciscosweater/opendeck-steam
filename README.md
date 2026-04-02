# Steam Linux OpenDeck Plugin

Linux-only OpenDeck plugin for launching installed Steam games from device buttons, resolving artwork automatically, and showing a running-state indicator.

## Features

- Discovers installed Steam games from `libraryfolders.vdf` and `appmanifest_*.acf`
- Exposes one configurable `Steam Game` action per button
- Launches games through `steam://rungameid/<appid>` for Steam client integration
- Uses local Steam grid artwork first, then Steam CDN, then SteamGridDB if configured
- Tracks running games from `~/.local/share/Steam/logs/gameprocess_log.txt`

## Requirements

- Linux
- Steam installed with at least one local library
- OpenDeck installed
- Rust toolchain with `cargo`

## Build

```bash
./scripts/build-opendeck.sh
```

This stages the plugin into `dist/dev.gustavof.oasteam.sdPlugin/`.

By default the build targets `x86_64-unknown-linux-gnu`. To build for ARM64 instead:

```bash
TARGET_TRIPLE=aarch64-unknown-linux-gnu ./scripts/build-opendeck.sh
```

## Deploy Locally

```bash
./scripts/deploy-opendeck.sh
```

By default this copies the staged plugin to `${XDG_CONFIG_HOME:-$HOME/.config}/opendeck/plugins/`.

## Configure In OpenDeck

1. Install or deploy the plugin.
2. Add the `Steam Game` action to a button.
3. Select an installed Steam game in the property inspector.
4. Optionally add a SteamGridDB API key to improve artwork fallback coverage.

The SteamGridDB key is optional. Without it, the plugin still uses local Steam artwork and Steam CDN artwork when available.

## Development Checks

```bash
cargo check
cargo test
```

## Project Layout

- `src/`: Rust plugin runtime
- `assets/`: OpenDeck manifest and action icons
- `pi/`: property inspector UI
- `scripts/`: local build and deploy helpers
