"""Measure bass sustain against private DI recordings. See docs/roadmap.md."""

import argparse
from array import array
import json
import random
from math import log10
from pathlib import Path
from statistics import mean
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RATE = 48000
STANDARD = [(key, 0.8) for key in (28, 33, 38, 43, 35, 40, 45, 50, 55, 60)]
STANDARD += [(key, 0.5) for key in (28, 33, 38, 43)]
SWEEP = [(key, v) for v in (0.8, 0.5, 0.8) for key in range(45, 56)]


def spinus_commands(plugins, notes, references, vesper=False):
    """Make a standalone Spinus project batch for the installed Windows VST3 bridges."""
    commands = []

    def add(command, alias=None, **params):
        item = {"command": command, "params": params}
        if alias:
            item["as"] = alias
        commands.append(item)

    add("project.setTempo", bpm=60)
    # Spinus uses 960 ticks per beat. The reference basses sound one octave below MIDI.
    events = [{"start": i * 3840, "length": 2880, "pitch": key + 12, "velocity": velocity}
              for i, (key, velocity) in enumerate(notes)]
    for tag in (("vesper",) if vesper else ("tawny", "serotine")):
        ref = references[tag]
        name = f"{tag.title()} reference"
        plugin = {"format": "VST3", "name": ref["name"], "manufacturer": ref["manufacturer"],
                  "fileOrIdentifier": str(plugins.resolve() / ref["bundle"])}
        add("channel.add", tag, name=name, instrument={"kind": "plugin", "plugin": plugin})
        add("insert.set", insert=f"${tag}.insert", name=name, volumeDb=0.0, pan=0.0)
        add("lane.add", f"lane{tag}", name=name)
        device = f"${tag}.device"
        if ref.get("preset"):
            add("device.loadPreset", device=device, preset=ref["preset"])
        for field in ("text", "values"):
            if ref.get(field):
                add("device.setParameters", device=device, **{field: ref[field]})
        length = len(events) * 3840
        pattern = f"$notes{tag}.pattern"
        add("pattern.add", f"notes{tag}", name=name, length=length)
        add("pattern.setNotes", pattern=pattern, channel=f"${tag}.channel", notes=events)
        add("pattern.setLength", pattern=pattern, length=length)
        add("clip.addPattern", lane=f"$lane{tag}.lane", pattern=pattern, start=0)
    return commands


def render(instrument, model, directory, notes, *, picked=False):
    script = directory / "notes.toml"
    wav = directory / "notes.wav"
    clip = f"""instrument = {json.dumps(str(instrument.resolve()), ensure_ascii=False)}
duration_s = {4 * len(notes)}.0
sample_rate = {RATE}.0
[settings]
keyswitch_base = 0
plucking = "{'pick' if picked else 'fingers'}"
pickup = "{'bridge' if picked else 'middle'}"
string_model = "{model}"
"""
    for i, (key, velocity) in enumerate(notes):
        clip += f"""[[events]]
t = {4 * i}.0
key = {key}
len = 3.0
velocity = {velocity}
"""
    script.write_text(clip, encoding="utf-8")
    subprocess.run([ROOT / "target/release/wingfret", "play", script, "-o", wav],
                   check=True, stdout=subprocess.DEVNULL)
    return wav


def fades(wav, notes):
    samples = array("f", subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", wav, "-t", str(4 * len(notes)),
        "-af", "pan=mono|c0=c0", "-ar", str(RATE), "-f", "f32le", "-"
    ]))
    if sys.byteorder != "little":
        samples.byteswap()
    result = []
    for i in range(len(notes)):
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
    parser.add_argument("--tawny", type=Path)
    parser.add_argument("--serotine", type=Path)
    parser.add_argument("--vesper-reference", type=Path, help="compare Vesper to this picked five-string stem")
    parser.add_argument("--vesper", action="store_true", help="generate the five-string reference with --spinus")
    parser.add_argument("--instruments", type=Path, default=ROOT / "instruments")
    sequence = parser.add_mutually_exclusive_group()
    sequence.add_argument("--sweep", action="store_true", help="repeat A2 to G3 at 0.8, 0.5, 0.8")
    sequence.add_argument("--neck", action="store_true", help="C4 down to E1, then back up")
    sequence.add_argument("--order", action="store_true", help="swap neck velocities, then shuffle")
    parser.add_argument("--spinus", type=Path, metavar="VST3_DIR",
                        help="print Spinus command JSON for this plugin directory and exit")
    parser.add_argument("--references", type=Path,
                        default=Path.home() / ".config/wingfret/bass-references.json",
                        help="local plugin settings for --spinus")
    args = parser.parse_args()
    if args.vesper and not args.spinus:
        parser.error("--vesper is for --spinus, use --vesper-reference WAV to compare")
    vesper = args.vesper or args.vesper_reference is not None
    notes = SWEEP if args.sweep else STANDARD
    width = 11 if args.sweep else len(notes)
    if args.neck or args.order:
        keys = list(range(23 if vesper else 28, 61))
        width = len(keys)
        down, up = (0.65, 0.8) if args.order else (0.8, 0.65)
        notes = [(k, down) for k in reversed(keys)] + [(k, up) for k in keys]
        if args.order:
            random.Random(45).shuffle(keys)
            notes += [(k, up) for k in keys]
    if args.spinus:
        if args.tawny or args.serotine or args.vesper_reference:
            parser.error("--spinus generates a batch and takes no audio inputs")
        try:
            settings = json.loads(args.references.read_text(encoding="utf-8"))
            commands = spinus_commands(args.spinus, notes, settings, vesper)
        except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
            parser.error(f"check local plugin settings in {args.references}: {error}")
        print(json.dumps(commands, indent=2))
        return
    if args.vesper_reference:
        if args.tawny or args.serotine:
            parser.error("run --vesper-reference separately from the four-string comparison")
        references = [("vesper", "Vesper reference", args.vesper_reference)]
    else:
        if not args.tawny or not args.serotine:
            parser.error("supply --vesper-reference or both --tawny and --serotine")
        references = [("tawny", "Tawny reference", args.tawny), ("serotine", "Serotine reference", args.serotine)]
    print("RMS fade in dB by MIDI key, then mean absolute error in dB")
    with tempfile.TemporaryDirectory() as tmp:
        for bass, label, reference in references:
            target = fades(reference, notes)
            models = {}
            for model in ["waveguide", "modal"]:
                wav = render(args.instruments / f"{bass}.toml", model, Path(tmp), notes, picked=vesper)
                models[model] = fades(wav, notes)
            for i in range(0, len(notes), width):
                if len(notes) > width:
                    print(f"Pass {1 + i // width}, velocity {notes[i][1]}")
                print(" " * 20, *(f"{k:5}" for k, _ in notes[i:i + width]), "  MAE")
                ref = target[i:i + width]
                print(f"{label:20}", *(f"{v:5.1f}" for v in ref))
                for model, values in models.items():
                    actual = values[i:i + width]
                    error = mean(abs(a - b) for a, b in zip(actual, ref))
                    print(f"{bass + ' ' + model:20}", *(f"{v:5.1f}" for v in actual), f"{error:5.2f}")


if __name__ == "__main__":
    main()
