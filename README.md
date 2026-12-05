# RTL-SDR-Web

> **Listen to your RTL-SDR dongle from any browser, powered by a native Rust driver.**

RTL-SDR-Web by OpenHamLab is an open-source radio console with live spectrum, waterfall, tuning, and audio on desktop and phone. It ships a native Rust RTL-SDR driver and drop-in replacements for the classic `rtl_*` tools.

<table>
  <tr>
    <td><img src="docs/images/desktop.webp" alt="Radio console on a desktop browser" width="640"></td>
    <td><img src="docs/images/mobile.webp" alt="Radio console on a phone" width="131"></td>
  </tr>
</table>

## 🚀 Features

| Feature | Status | Notes |
|----------|---------|-------|
| 🔋 **Remote Stop and Start** | ✅ Done | Stop the receiver from the browser to close the USB dongle, keeping it cool and saving power; start it again with one click |
| 📱 **Phone Playback** | ✅ Done | Audio keeps playing with the screen locked (MP3, or HLS on Safari) |
| 📻 **Browser Radio Console** | ✅ Done | Live spectrum and scrolling waterfall with click, drag, scroll, and pinch tuning |
| 🎛️ **Demodulation** | ✅ Done | WFM, NFM, AM, USB, and LSB; 48 kHz mono audio with WFM de-emphasis |
| ⭐ **Saved Channels** | ✅ Done | Stored on the server; each browser also remembers its last tuning |
| 🌐 **Remote Receiver** | ✅ Done | Receiver and web server can run on separate machines |
| 🧪 **Demo Mode** | ✅ Done | Synthetic stations to try everything without hardware |
| 🔌 **Native USB Driver** | ✅ Done | Linux; Windows (WinUSB) and macOS (IOKit) not yet verified on real systems |
| 📡 **Tuner Support** | ✅ Done | E4000, FC0012, FC0013, FC2580, R820T/R860, R828D, including RTL-SDR Blog V3, V4, and V4 Lite |
| 🧰 **Classic Tools** | ✅ Done | `rtl_sdr`, `rtl_tcp`, `rtl_test`, `rtl_fm`, `rtl_power`, `rtl_adsb`, `rtl_eeprom`, `rtl_biast` with original flags and output |
| ✈️ **ADS-B Decoding** | ✅ Done | CRC-checked frames with call sign, altitude, and velocity |
| ⚡ **EEPROM and Bias Tee** | ✅ Done | Backup, identity editing, presets, and bias tee control |
| 🧩 **C Library** | ✅ Done | Drop-in `librtlsdr` with all 46 public API functions |
| 🎧 **FM Stereo and RDS** | ❌ Not yet | FM audio is mono |

## 📦 Usage

Download the archive for your platform from the [latest release](https://github.com/openhamlab/rtl-sdr-web/releases/latest), extract it, and start the receiver and the web server:

```sh
tar -xzf rtl-sdr-web-v0.1.0-x86_64-linux-gnu.tar.gz
cd rtl-sdr-web-v0.1.0-x86_64-linux-gnu
./rtl-sdr list
./rtl-sdr serve --device 0 --frequency 100M
./rtl-sdr-web --receiver 127.0.0.1:7355
```

Run the receiver and web server in separate terminals, then open http://127.0.0.1:8090 and press **Start audio**. To use it from a phone on your LAN, add `--listen 0.0.0.0:8090` to `rtl-sdr-web` and open `http://<this machine's IP>:8090`.

- **Linux:** to use the dongle without root, install the included udev rules and reconnect it: `sudo cp rtl-sdr.rules /etc/udev/rules.d/ && sudo udevadm control --reload-rules`
- **Windows:** install the WinUSB driver for the dongle with [Zadig](https://zadig.akeo.ie/), then run `rtl-sdr.exe` and `rtl-sdr-web.exe`.
- **macOS:** the binaries are not signed; clear the download quarantine first with `xattr -dr com.apple.quarantine .` inside the extracted folder.

Windows and macOS builds have not yet been tested with real hardware. Each release also includes the classic `rtl_*` tools, the `librtlsdr` C library with headers, and a `SHA256SUMS` file.

## 🛠️ Build from Source

Install Rust with [rustup](https://rustup.rs/), then build:

```sh
cargo build --release --workspace --locked
```

The programs are in `target/release`; start them the same way as above:

```sh
./target/release/rtl-sdr list
./target/release/rtl-sdr serve --device 0 --frequency 100M
./target/release/rtl-sdr-web --receiver 127.0.0.1:7355
```

More in the docs: [browser console](docs/web.md), [command-line tools](docs/cli.md), [hardware support](docs/hardware.md), [architecture](docs/architecture.md), and [building and testing](docs/development.md).

## 📄 License

This project is licensed under **GPL-2.0-or-later** ([LICENSE](LICENSE)). The `rtl-sdr-web` program is **GPL-3.0-or-later** ([LICENSE-GPL-3.0](LICENSE-GPL-3.0)) because it links LGPL-3.0 and Apache-2.0 libraries.

Based on [RTL-SDR Blog's driver](https://github.com/rtlsdrblog/rtl-sdr-blog) and [Osmocom RTL-SDR](https://osmocom.org/projects/rtl-sdr/wiki). See [NOTICE](NOTICE) for upstream attribution. This is an independent project, not an official RTL-SDR Blog release.
