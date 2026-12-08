# Command-line tools

## CLI examples

```sh
# Connected receivers, with their index and serial for --device:
rtl-sdr list

# Two seconds of unsigned 8-bit interleaved IQ:
rtl-sdr capture --frequency 100M --samples 2048000 --output radio.cu8

# Demodulate to 48 kHz signed 16-bit little-endian mono audio:
rtl-sdr fm --frequency 100M --mode wbfm --seconds 10 --output radio.s16
rtl-sdr fm --frequency 100M --mode wbfm --seconds 0 | aplay -r 48000 -f S16_LE -c 1

# One frequency sweep; CSV uses relative dBFS, not calibrated dBm:
rtl-sdr power --start 88M --end 108M --bin 10k --output fm-band.csv

# Real RTL2832U counter continuity test:
rtl-sdr test --seconds 10

# IQ server for existing rtl_tcp clients:
rtl-sdr tcp --listen 127.0.0.1:1234 --frequency 100M

# CRC-valid DF17/DF18 Mode S / ADS-B frames:
rtl-sdr adsb
# Add DF11 short frames, address-verified DF0/4/5/16/20/21 replies, and decoded fields:
rtl-sdr adsb --short --all-formats --verbose

# Device maintenance:
rtl-sdr eeprom --read backup.bin
rtl-sdr eeprom --manufacturer RTLSDRBlog --product 'Blog V4' --serial 00000001
rtl-sdr eeprom --force-bias on
rtl-sdr eeprom --preset realtek_oem
rtl-sdr bias --on
rtl-sdr bias --gpio 1 --off
rtl-sdr gpio --gpio 1 --input
```

## Upstream-compatible tools

The release build also produces `rtl_sdr`, `rtl_tcp`, `rtl_test`, `rtl_fm`, `rtl_power`, `rtl_adsb`, `rtl_eeprom`, and `rtl_biast`. They accept the original flags (GNU `getopt` style, including permuted operands), parse numbers the way the C tools do (`atof`/`atofs` suffixes), and print the same messages and output formats, so existing scripts keep working:

```sh
rtl_sdr -f 100M -s 2.4M -n 24000000 capture.cu8
rtl_fm -M wbfm -f 100.8M | aplay -r 32k -f S16_LE
rtl_fm -f 118M:137M:25k -l 70 -M am aviation.s16       # scanning with squelch
rtl_power -f 88M:108M:125k -i 10 -w hamming -c 20% -e 1h fm.csv
rtl_adsb -V -S
rtl_tcp -a 0.0.0.0 -p 1234
rtl_eeprom -g realtek_oem
```

Like a default upstream build, they do not detach the Linux DVB driver. Set `RTLSDR_DETACH_KERNEL_DRIVER=1` to detach it and restore it on exit, the runtime equivalent of upstream's `DETACH_KERNEL_DRIVER` build option. The C library honors the same variable.

Two internal differences: `rtl_fm` and `rtl_adsb` pass USB blocks through a bounded queue rather than overwriting a single shared buffer when demodulation falls behind, and `rtl_fm -t` with a negative value exits on squelch as its help text describes.

Use `rtl-sdr --help` for available options. Add `--demo` to capture, demodulate, sweep, or serve synthetic signals. EEPROM and GPIO commands require a real receiver; raw EEPROM writes verify every changed byte after programming.
