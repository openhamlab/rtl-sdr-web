# Building and testing

Install Rust using [rustup](https://rustup.rs/). The checked-in toolchain is Rust 1.100.0. No libusb, librtlsdr, CMake, C compiler, Node.js, npm, or frontend build is required to build this project. Cargo dependencies need to be available locally or downloaded from crates.io.

```sh
cargo build --release --workspace --locked
cargo test --workspace --locked
cargo fmt --all -- --check
python3 scripts/cli-smoke.py
```

Two real-socket integration tests are explicitly opt-in because the development sandbox forbids listening sockets. On an unrestricted host, run them as well:

```sh
cargo test --workspace --locked -- --include-ignored
```

The default suite still exercises the actual receiver and gateway together over an in-memory framed byte stream, plus HTTP routing, validation, DSP, EEPROM, and mocked USB register IO. Optional browser checks are available in `scripts/browser-smoke.mjs` (requires a separately installed Playwright) and `node scripts/audio-worklet.test.cjs` (Node only). Browser smoke checks use an explicitly simulated receiver connection.

USB access goes directly through each operating system's API, behind one Rust boundary (`usb::devices`, control/bulk transfers, and queued streaming). Nothing links to libusb or the original C implementation:

| OS | Backend | Status |
| --- | --- | --- |
| Linux | usbfs ioctls; queued URBs for streaming, single-URB sync reads, optional zero-copy (`RTLSDR_ZEROCOPY=1`) | Tested on an RTL-SDR Blog V4 |
| Windows | WinUSB (install the WinUSB driver, for example with Zadig); overlapped reads for streaming | Compiles and lints for `x86_64-pc-windows-gnu`; not yet run on Windows |
| macOS | IOKit `IOUSBDeviceInterface182`/`IOUSBInterfaceInterface182`; `ReadPipeAsync` on a run loop for streaming | Compiles and lints for `aarch64-apple-darwin`; not yet run on macOS |

The web server can be built independently with `cargo build -p rtl-sdr-web --release`.

Optional upstream compatibility tests (the test oracle/consumer requires a C compiler; the Rust implementation does not):

```sh
cargo build --example tuner_trace --locked
python3 -u scripts/upstream-parity.py ../rtl-sdr-blog
python3 -u scripts/c-api-smoke.py
```

The tuner parity suite compares initialization, tuning at frequency boundaries, gain, automatic/manual modes, filter bandwidths, and VCO recalibration paths against the actual original C functions. See [C ABI setup](../c-api/README.md) for private installation and compatibility details.

The upstream-compatible tools have their own parity suites. Each compiles the original `rtl_power.c`, `rtl_fm.c`, or `rtl_adsb.c` with USB calls stubbed, feeds the C and Rust versions identical IQ bytes, and requires byte-identical output:

```sh
python3 -u scripts/power-parity.py ../rtl-sdr-blog   # 672 cases: ranges, crop, boxcar/FIR, all windows, peak hold
python3 -u scripts/fm-parity.py ../rtl-sdr-blog      # 42 cases: every mode, atan variant, filter, resampler, squelch
python3 -u scripts/adsb-parity.py ../rtl-sdr-blog [capture.cu8]   # quality levels, error limits, short frames, verbose
```

One intentional difference: with very wide `rtl_power` spans and a crop, upstream's `(int)` conversion of an out-of-range double is undefined behavior (on x86 it produces negative frequencies and `inf` step sizes). The Rust port saturates instead, which matches upstream's behavior on ARM.
