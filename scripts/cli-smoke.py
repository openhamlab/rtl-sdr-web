#!/usr/bin/env python3
"""Exercise release executables with synthetic RF; never open a USB device."""
import math
import pathlib
import struct
import subprocess
import tempfile

root = pathlib.Path(__file__).resolve().parents[1]
binary = root / "target/release/rtl-sdr"


def run(*arguments, success=True):
    result = subprocess.run([str(binary), *arguments], capture_output=True, timeout=10)
    assert (result.returncode == 0) == success, result.stderr.decode()
    return result


with tempfile.TemporaryDirectory(prefix="rtl-sdr-smoke-") as directory:
    directory = pathlib.Path(directory)
    iq, audio, power = (directory / name for name in ["radio.cu8", "radio.s16", "power.csv"])
    run("--help")
    run("capture", "--demo", "--samples", "16384", "--output", str(iq))
    assert iq.stat().st_size == 32768
    run("fm", "--demo", "--mode", "am", "--samples", "262144", "--output", str(audio))
    samples = struct.unpack("<" + "h" * (audio.stat().st_size // 2), audio.read_bytes())
    assert len(samples) == 12288 and max(samples) > 1000 and min(samples) < -1000
    run("power", "--demo", "--start", "99.8M", "--end", "100.2M", "--output", str(power))
    rows = power.read_text().splitlines()
    assert rows[0] == "unix_seconds,frequency_hz,power_dbfs" and len(rows) > 20
    for row in rows[1:]:
        _, hz, level = row.split(",")
        assert 99.8e6 <= float(hz) < 100.2e6 and math.isfinite(float(level))
    result = run("test", "--demo", "--samples", "16384")
    assert b"missing_bytes_modulo_256=0" in result.stdout
    run("adsb", "--demo", "--samples", "16384", "--output", str(directory / "frames.txt"))
    run("capture", "--rate", "400k", success=False)
    run("bias", "--demo", "--on", success=False)
    subprocess.run([str(root / "target/release/rtl-sdr-web"), "--help"], check=True, stdout=subprocess.DEVNULL, timeout=5)
print("CLI smoke checks passed: capture, audio, FFT sweep, counter test, ADS-B, validation, web-server help.")
