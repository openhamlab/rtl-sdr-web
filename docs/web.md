# Browser console

## Try the browser without hardware

Terminal 1 — the receiver:

```sh
cargo run --release -p rtl-sdr-rust -- serve --demo
```

Terminal 2 — the separate web server:

```sh
cargo run --release -p rtl-sdr-web  # connects to a receiver on this machine (127.0.0.1:7355); use --receiver IP:PORT otherwise
```

Open **http://127.0.0.1:8090**. Demo mode is explicitly labeled **SIMULATOR**: it generates synthetic stations at 99.8, 100.0, and 100.2 MHz, with a 1 kHz tone at the main station. It does not receive real RF or test USB hardware. Press **Start audio** to permit browser playback.

Browser controls:

- Click the spectrum or waterfall to tune. Drag the spectrum to pan or move the channel, and drag its edges to resize it.
- Shift-drag the spectrum to pan the hardware center frequency.
- Scroll or pinch the spectrum to change the displayed span.
- Enter an exact frequency in MHz, or use arrow keys on either plot (Shift for larger steps).
- Select WFM, NFM, AM, USB, or LSB, bandwidth, gain, sample rate, PPM correction, squelch, and bias tee.
- Save the current channel in **Saved channels**, and load one from the list or the spectrum toolbar dropdown.
- Audio is 48 kHz mono. WFM includes 75 µs de-emphasis. Desktop browsers use Web Audio with a bounded jitter buffer (AudioWorklet on secure origins/localhost, scheduled buffers over plain HTTP). Phones play a server-side MP3 stream (HLS on Safari) so audio keeps playing with the screen locked.

## Use a real receiver

```sh
cargo run --release -- list
cargo run --release -- serve
```

`serve` opens device 0 tuned to 100 MHz by default; pass `--device` or `--frequency` to change them. With several receivers connected, `list` shows the index and serial to pass to `--device`.

USB permissions must allow the user to open the device. [rtl-sdr.rules](../rtl-sdr.rules) is copied from upstream; install it in your system's udev rules directory and reconnect the receiver if necessary. If the Linux DVB-T driver (`dvb_usb_rtl28xxu`) has claimed the receiver, `rtl-sdr` detaches it automatically and restores it when the device closes; no other driver is ever detached. Pass `--no-detach` to leave it attached.

For separate machines, bind the receiver to its LAN address and configure the gateway to connect to that address:

```sh
# Receiver machine, for example 192.168.1.10:
rtl-sdr serve --listen 192.168.1.10:7355
# or listen on all interfaces:
rtl-sdr serve --listen 0.0.0.0:7355

# Gateway machine:
rtl-sdr-web --receiver 192.168.1.10:7355 --listen 127.0.0.1:8090
```

Services default to loopback. The receiver protocol has no authentication or encryption; use a trusted network or an SSH tunnel. The web server enforces same-origin browser control and limits WebSocket message size and command rate.

To open the console from another device on your trusted LAN, start the gateway with `--listen 0.0.0.0:8090` and visit `http://GATEWAY_IP:8090`.

## Optional: nginx reverse proxy

To serve the console under a host name such as `sdr.test`, proxy it with nginx. WebSocket upgrade headers are required, and `Host` must be forwarded so the gateway's same-origin check passes:

```nginx
server {
    listen 80;

    server_name sdr.test;

    location / {
        proxy_pass http://127.0.0.1:8090;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
    }
}
```

Change `proxy_pass` if the gateway was started with a different `--listen` address.

## Saved channels and remembered tuning

The gateway stores saved channels in `~/.config/rtl-sdr/web.json` (or `$XDG_CONFIG_HOME/rtl-sdr/web.json`); pass `--config FILE` to use another file. It refuses to start if the file is not valid JSON rather than overwriting it. Saved channels store frequency, mode, bandwidth, gain, squelch, and sample rate; PPM correction and bias tee stay with the current settings.

Each browser remembers its last tuning (the same fields) in an `rtl-tuning` cookie and re-applies it once when the page opens.
