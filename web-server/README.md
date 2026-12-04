# Browser gateway

This folder is a separate Rust package, `rtl-sdr-web`. It depends only on HTTP/WebSocket libraries and the shared protocol, not the radio driver. The USB dongle stays with the receiver process.

```sh
# Start the receiver separately, from the repository root:
cargo run --release -p rtl-sdr-rust -- serve --demo

# Run the gateway from this folder (another terminal):
cargo run --release -- --receiver 127.0.0.1:7355 --listen 127.0.0.1:8090
```

Open http://127.0.0.1:8090 and press **Start audio**. Replace the receiver address to connect to a receiver on another machine. The receiver must be listening on a reachable interface. See [the browser console guide](../docs/web.md) for controls and setup, and [architecture](../docs/architecture.md) for the protocol. This package is GPL-3.0-or-later; see [NOTICE](../NOTICE).

Assets in `web/` are embedded into the executable at compile time; there is no npm build. Restart/rebuild the gateway after editing assets. HTTP routes are `/`, `/app.js`, `/style.css`, `/audio-worklet.js`, `/images/logo.svg`, `/audio.mp3`, `/live.m3u8`, `/live/{segment}`, `/presets`, `/presets/{name}`, `/health`, and `/ws`.

The gateway stores saved channels in `~/.config/rtl-sdr/web.json` (or `$XDG_CONFIG_HOME/rtl-sdr/web.json`); pass `--config FILE` to use another file. It refuses to start if the file is not valid JSON rather than overwriting it. Saved channels store frequency, mode, bandwidth, gain, squelch, and sample rate; PPM correction and bias tee stay with the current settings.

Each browser remembers its last tuning (the same fields) in an `rtl-tuning` cookie and re-applies it once when the page opens.
