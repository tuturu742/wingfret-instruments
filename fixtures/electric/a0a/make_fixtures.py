#!/usr/bin/env python3
"""Writes the A0a electric baseline event lists as JSON lines.
No dependencies beyond Python 3.11. From the repository root:

  python3 -I fixtures/electric/a0a/make_fixtures.py           rewrite the lists
  python3 -I fixtures/electric/a0a/make_fixtures.py --check   compare with the files, change nothing

One list per model: every open string struck in a downstroke every 250 ms for 60 s at 48 kHz,
the sustain pedal held. The cadence, the gap between strings and the velocity are those of the
acoustic sustain lists in fixtures/acoustic/a8, so costs compare like with like.

The first line of a file is its header. It states everything a render depends on, so the same
events and settings can be rebuilt by anyone. Every other line is one event with its time in
samples.
"""
import json
import os
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))

RATE_HZ = 48_000
BLOCK_FRAMES = 128
STROKES = 240
STROKE_EVERY_SAMPLES = 12_000  # 250 ms
DURATION_SAMPLES = STROKES * STROKE_EVERY_SAMPLES  # 60 s
# The acoustic lists spread six courses evenly over 24 ms: 4.8 ms a string, rounded to the
# nearest sample. Every model here keeps that gap, so a stroke on more strings takes longer.
GAP_MS = 4.8
VELOCITY = 1.0
SUSTAIN_CC = 64

# What EngineSettings::default() holds, written out, with the three values the plugin plays
# by default and Bench sets (pitch_glide, string_beating, keyswitches off).
GUITAR = {
    "string_model": "waveguide",
    "pitch_glide": 1.0,
    "string_beating": 1.0,
    "noise": 0.5,
    "fret_buzz": 0.0,
    "humanize": 0.0,
    "humanize_seed": 1,
    "lookahead_ms": 0.0,
    "piezo_mix": 0.0,
    "reference_hz": 440.0,
    "capo": 0.0,
    "plucking": "pick",
    "pick_position_m": 0.09,
    "pick_hardness": 0.7,
    "pickup_selector": "bridge",
    "release_mute": 0.85,
    "idle_mute": True,
    "damping": 0.0,
    "heavy_strings": False,
    "fretless": False,
    "keyswitches": False,
    "strum_mode": "off",
}
# The Bass entry's defaults, as the performance script loader applies them to a bass.
BASS = dict(GUITAR, plucking="fingers", pick_position_m=0.14, pickup_selector="middle")

MODELS = [
    ("wren", GUITAR),
    ("noctule", GUITAR),
    ("vesper", BASS),
]


def open_keys(model):
    """The open strings of the instrument file, lowest first: the order of a downstroke."""
    with open(os.path.join(ROOT, "instruments", f"{model}.toml"), "rb") as f:
        inst = tomllib.load(f)
    notes = [s["note"] for s in inst["strings"]]
    assert all(float(n).is_integer() for n in notes), notes
    keys = sorted(int(n) for n in notes)
    assert len(set(keys)) == len(keys), keys
    return inst["kind"] if "kind" in inst else None, keys


def offsets(strings):
    return [round(i * GAP_MS * RATE_HZ / 1000) for i in range(strings)]


def build(model, settings):
    _, keys = open_keys(model)
    offs = offsets(len(keys))
    assert offs[-1] < STROKE_EVERY_SAMPLES
    header = {
        "fixture": f"{model}-sustain",
        "family": "electric",
        "instrument": f"instruments/{model}.toml",
        "rate_hz": RATE_HZ,
        "block_frames": BLOCK_FRAMES,
        "duration_samples": DURATION_SAMPLES,
        "measurement": "[0, duration_samples)",
        "after_measure": "nothing is released: the pedal stays down, use a new engine for each run",
        "strings_open_midi": keys,
        "stroke": "down",
        "stroke_string_offsets_samples": offs,
        "stroke_every_samples": STROKE_EVERY_SAMPLES,
        "first_stroke_samples": 0,
        "strokes": STROKES,
        "excitations_per_stroke": len(keys),
        "velocity": VELOCITY,
        "velocity_curve": "none: the engine takes the event's velocity, 0 to 1, as it is",
        "humanisation": "off",
        "seed": settings["humanize_seed"],
        "tuning": "the instrument file's, no retune",
        "rig": "off: the DI output, no amp and no cabinet",
        "engine_settings": settings,
    }
    events = [{"t": 0, "event": "cc", "channel": 0, "cc": SUSTAIN_CC, "value": 1.0}]
    for stroke in range(STROKES):
        start = stroke * STROKE_EVERY_SAMPLES
        for key, off in zip(keys, offs):
            events.append(
                {"t": start + off, "event": "note_on", "channel": 0, "key": key, "velocity": VELOCITY}
            )
    check(header, events)
    return "".join(json.dumps(line) + "\n" for line in [header] + events)


def check(header, events):
    assert events[0]["event"] == "cc" and events[0]["t"] == 0
    notes = events[1:]
    assert len(notes) == header["strokes"] * header["excitations_per_stroke"]
    assert all(a["t"] <= b["t"] for a, b in zip(events, events[1:])), "events out of order"
    assert all(0 <= e["t"] < header["duration_samples"] for e in events)
    assert all(e["event"] == "note_on" and e["velocity"] == VELOCITY for e in notes)
    n = header["excitations_per_stroke"]
    for stroke in range(header["strokes"]):
        chunk = notes[stroke * n : (stroke + 1) * n]
        assert [e["key"] for e in chunk] == header["strings_open_midi"]
        start = stroke * header["stroke_every_samples"]
        assert [e["t"] - start for e in chunk] == header["stroke_string_offsets_samples"]


def main():
    only_check = sys.argv[1:] == ["--check"]
    assert only_check or not sys.argv[1:], "usage: make_fixtures.py [--check]"
    stale = []
    for model, settings in MODELS:
        text = build(model, settings)
        path = os.path.join(HERE, f"{model}-sustain.events.jsonl")
        if only_check:
            with open(path, encoding="utf-8") as f:
                if f.read() != text:
                    stale.append(os.path.basename(path))
        else:
            with open(path, "w", encoding="utf-8") as f:
                f.write(text)
        print(f"{os.path.basename(path)}: {text.count(chr(10)) - 1} events")
    if stale:
        sys.exit("differs from the generator: " + ", ".join(stale))


if __name__ == "__main__":
    main()
