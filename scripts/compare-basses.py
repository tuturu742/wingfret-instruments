"""Measure four-string bass sustain against private DI recordings. See docs/roadmap.md."""

import argparse
from array import array
import json
from math import log10
from pathlib import Path
from statistics import mean
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RATE = 48000
KEYS = [28, 33, 38, 43, 35, 40, 45, 50, 55, 60, 28, 33, 38, 43]


def render(instrument, model, directory):
    script = directory / "notes.toml"
    wav = directory / "notes.wav"
    clip = f"""instrument = {json.dumps(str(instrument.resolve()), ensure_ascii=False)}
duration_s = {4 * len(KEYS)}.0
sample_rate = {RATE}.0
[settings]
keyswitch_base = 0
plucking = "fingers"
pickup = "middle"
string_model = "{model}"
"""
    for i, key in enumerate(KEYS):
        clip += f"""[[events]]
t = {4 * i}.0
key = {key}
len = 3.0
velocity = {0.8 if i < 10 else 0.5}
"""
    script.write_text(clip, encoding="utf-8")
    subprocess.run([ROOT / "target/release/wingfret", "play", script, "-o", wav],
                   check=True, stdout=subprocess.DEVNULL)
    return wav


def fades(wav):
    samples = array("f", subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", wav, "-t", str(4 * len(KEYS)),
        "-af", "pan=mono|c0=c0", "-ar", str(RATE), "-f", "f32le", "-"
    ]))
    if sys.byteorder != "little":
        samples.byteswap()
    result = []
    for i in range(len(KEYS)):
        slot = samples[i * 4 * RATE:(i + 1) * 4 * RATE]
        if len(slot) < 3 * RATE:
            raise ValueError(f"{wav} ends before note {i + 1} finishes")
        threshold = 0.05 * max(map(abs, slot[:3 * RATE]))
        onset = next((j for j, x in enumerate(slot) if abs(x) > threshold), None)
        if onset is None or onset > RATE // 2 or threshold == 0:
            raise ValueError(f"{wav} missing or late note in slot {i + 1}")
        start = max(0, onset - RATE // 1000)

        def power(begin_ms, end_ms):
            window = slot[start + begin_ms * RATE // 1000:start + end_ms * RATE // 1000]
            return sum(x * x for x in window) / len(window)

        result.append(10 * log10(power(50, 350) / power(1500, 2500)))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bass-j", required=True, type=Path)
    parser.add_argument("--bass-p", required=True, type=Path)
    parser.add_argument("--instruments", type=Path, default=ROOT / "instruments")
    args = parser.parse_args()
    print("RMS fade in dB by MIDI key, then mean absolute error in dB")
    print(" " * 20, *(f"{k:5}" for k in KEYS), "  MAE")
    with tempfile.TemporaryDirectory() as tmp:
        for bass, label, reference in [("tawny", "Bass J", args.bass_j),
                                       ("serotine", "Bass P", args.bass_p)]:
            target = fades(reference)
            print(f"{label:20}", *(f"{v:5.1f}" for v in target))
            for model in ["waveguide", "modal"]:
                wav = render(args.instruments / f"{bass}.toml", model, Path(tmp))
                actual = fades(wav)
                error = mean(abs(a - b) for a, b in zip(actual, target))
                print(f"{bass + ' ' + model:20}", *(f"{v:5.1f}" for v in actual), f"{error:5.2f}")


if __name__ == "__main__":
    main()
