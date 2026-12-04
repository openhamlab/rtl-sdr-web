# Hardware support and limits

| Area | Current implementation |
| --- | --- |
| USB and demodulator | Native control/bulk IO on Linux, Windows (WinUSB), and macOS (IOKit); register configuration, FIR setup, rates, correction, AGC, counter mode, GPIO, EEPROM |
| Tuners | E4000, FC0012, FC0013, FC2580, R820T/R860, and R828D, including Blog V3, V4, and V4 Lite; unknown-tuner direct-sampling fallback |
| Blog behavior | V4 HF upconversion/input routing/notches, V4 Lite routing, V3 automatic direct sampling, forced bias tee, PLL dithering |
| Streaming | Queued asynchronous USB transfers (15 × 256 KiB by default) on a dedicated thread with bounded hand-off, optional usbfs zero-copy, rtl_tcp server that never blocks USB on a slow client |
| Tools | All upstream tools with original flags and output; plus the `rtl-sdr` multi-command CLI, receiver service, and browser UI |
| ADS-B | Upstream `rtl_adsb` output; native decoder with CRC-checked DF17/18 and DF11, address-verified DF0/4/5/16/20/21, call sign, altitude, and velocity fields |
| EEPROM | Raw backup/write, identity editing, forced bias tee, and upstream's five preset configurations |
| C ABI | All 46 `RTLSDR_API` exports in the original public header; callback streaming uses the queued transfers and no longer holds the device lock while waiting for data |
| Browser | Live spectrum, scrolling waterfall, click/drag tuning, panning, zoom, saved channels, audible demodulated audio including locked-screen playback on phones |

FM audio is mono; there is no broadcast stereo or RDS decoder. ADS-B outputs frames and decoded fields, not a map or a CPR position tracker. The continuity test reports missing bytes modulo the counter's 256-byte period; its wall-clock rate estimate is not precision oscillator calibration. `rtl-sdr power` levels are dBFS relative to digital full scale; `rtl_power` uses upstream's uncalibrated "dbm" scale.

Verified on an RTL-SDR Blog V4 (R828D) on Linux: 15 s at 2.4 MS/s with zero lost samples (the previous blocking reads lost bytes in the same test), `rtl_sdr` async and sync capture, `rtl_test`, an FM band `rtl_power` sweep, `rtl_fm` wideband FM on two broadcast stations, live ADS-B decoding of two aircraft, and Ctrl-C shutdown. Not yet verified: RF level and frequency accuracy against a reference, Windows and macOS on real systems, and third-party applications (SoapySDR, SDR++) against the Rust `librtlsdr.so`.
