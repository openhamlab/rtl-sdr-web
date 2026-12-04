# librtlsdr-compatible ABI

This separate package builds `librtlsdr.so` and `librtlsdr.a` entirely from Rust. `include/rtl-sdr.h` and `include/rtl-sdr_export.h` are the upstream public headers, retained with their copyright notices. The existing Rust CLI, driver, receiver service, and separate web server remain separate packages.

```sh
cargo build --release -p rtl-sdr-capi --locked
```

The shared library uses the Linux SONAME `librtlsdr.so.0`. For a private installation, put it in a directory of your choice and create a `librtlsdr.so.0` symlink pointing to `librtlsdr.so`. Point the consuming application's loader at that directory. Nothing is installed over a system driver automatically.

All functions declared `RTLSDR_API` in the supplied header are exported, including tuner configuration, crystals, direct/offset sampling, EEPROM, GPIO, synchronous reads, asynchronous callback reads, cancellation, and legacy `rtlsdr_wait_async`. Unknown/stale device tokens are rejected; active callback streams cannot be closed; callbacks execute outside device locks so retuning and cancellation from callbacks work. Streaming buffers follow upstream's default sizes and are bounded to 256 MiB total.

```sh
cargo test -p rtl-sdr-capi --locked
python3 -u scripts/c-api-smoke.py  # from repository root; optional C compiler test
```

The C compiler is used only by the optional consumer test, not by the library build. Register-sequence parity tests for the four legacy tuners are in `scripts/upstream-parity.py`; they compile the original external upstream sources as a test oracle. Physical device behavior, timing, and sustained USB throughput still require hardware validation. The native USB backend currently targets Linux.
