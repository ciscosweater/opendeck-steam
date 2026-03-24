# Steam Linux OpenDeck Plugin

Linux-only OpenDeck plugin for configuring Steam games on device buttons with local library discovery, artwork resolution and a running-state indicator.

## Features

- Lists installed Steam games from `libraryfolders.vdf` and `appmanifest_*.acf`
- One configurable `Steam Game` action per button
- Launches through `steam://rungameid/<appid>` for Steam client integration
- Uses Steam local grid artwork first, then Steam CDN, then SteamGridDB if configured
- Tracks running games from `~/.local/share/Steam/logs/gameprocess_log.txt`

## Build

```bash
./scripts/build-opendeck.sh
```

The staged plugin is written to `dist/dev.gustavof.oasteam.sdPlugin/`.
