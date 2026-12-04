# Architecture

```mermaid
flowchart LR
  USB[RTL-SDR dongle] <--> Receiver[Rust receiver service]
  Receiver <-->|TCP: framed JSON · port 7355| Web[Separate Rust web server]
  Web <-->|HTTP + WebSocket · port 8090| Browser[Browser: spectrum + tuning + audio]
```

- `src/`: Linux USB transport, RTL2832U configuration, tuner, DSP, receiver service, and CLI.
- `crates/protocol/`: versioned messages and network framing; no driver dependency.
- `c-api/`: Rust implementation of the upstream C ABI; builds `librtlsdr.so` and `librtlsdr.a` with the original public headers.
- **`web-server/`**: independent executable and browser assets. It talks to the receiver over TCP and never opens USB.

The receiver and web server can run on the same machine or separate machines. All browser listeners share one receiver and its tuning settings. The browser uses JavaScript and the Web Audio API; both server processes and the hardware driver are Rust.

## Protocol

Receiver messages are UTF-8 JSON preceded by a four-byte **big-endian length**, at most 2 MiB. Protocol version is 1. Commands are `configure` (complete validated settings plus an ID) and `ping`. Responses/events are `hello`, `state`, `error`, `frame`, `pong`, and `status`. The hello message includes tuner-specific gain choices; the browser uses those choices and the native CLI chooses the nearest supported manual gain. Frames contain FFT-shifted spectrum bins in dBFS and signed 16-bit mono audio samples at 48 kHz. See [the shared protocol](../crates/protocol/src/lib.rs).

The gateway reconnects to the receiver, discards queued commands from a lost connection, broadcasts frames to browser clients, and bounds queues to avoid accumulating stale audio. The UI has no CDN or external runtime dependencies.
