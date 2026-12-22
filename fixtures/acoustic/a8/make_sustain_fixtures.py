#!/usr/bin/env python3
"""Writes the A8 sustain fixtures as JSON lines in the shape of `AcousticEvent`.
No dependencies. Run: python3 -I make_sustain_fixtures.py

Files (48 kHz, times in samples):
  steel6-sustain.events.jsonl        six open courses, a downstroke every 250 ms for 60 s, pedal held
  steel12-sustain.events.jsonl       the same cadence and settings on the twelve-string
  <model>-single-strum.events.jsonl    one downstroke, then ten seconds of ring: the headroom fixture, both models
  <name>.events.rs                   the same events as Timed<AcousticEvent> literals, for a validity check

The first line of each JSON file is the header. It states the initial value of every control
with the key the contract uses, and every other setting the render depends on, so steel6 and
steel12 are comparable and anyone can regenerate the same events.

How to run a sustain list:
  prepare the harness with controls_initial and seed, then render events in blocks of
  block_frames. The measurement window is [0, duration_samples). The releases sit at
  duration_samples, which is the first sample after the window: render that block unmeasured,
  or call reset, before the engine is reused.

In triggered mode a note_on sets a held target and does not sound; a strum
sweeps the held targets. So every list puts its keys and CC64 down on sample 0 before the first
strum, and the sustain lists carry 240 strokes at 0, 12000, ... 2868000.

There is no hand-written expected log. The renderer's --dump-events is the source for that.
"""
import json
import os

RATE_HZ = 48_000
BLOCK_FRAMES = 128            # validation.md: ratios are taken at 48 kHz / 128 frames
STRUM_MS = 24                 # strum_ms, the spread of one stroke across all courses
STRUM_SAMPLES = STRUM_MS * RATE_HZ // 1000          # 1152
PAIR_SAMPLES = 96             # pair_ms default 2 ms
EVERY_SAMPLES = 250 * RATE_HZ // 1000               # 12,000
DURATION_S = 60
DURATION_SAMPLES = DURATION_S * RATE_HZ
TAIL_S = 10
RETAKE_FADE_MS = 8.0          # the engine's retake fade
SEED = 67

# The controls of Control::ALL, by the key Control::spec gives them.
CONTROLS = {
    "pluck_pos_m": 0.12,
    "hardness": 0.45,
    "palm_mute": 0.0,
    "strum_ms": float(STRUM_MS),
    "pair_ms": PAIR_SAMPLES * 1000 / RATE_HZ,
    "mic_distance_m": 0.35,
    "mic_angle_deg": 20.0,
    "width": 0.4,
    "piezo_mix": 0.5,
    "gain_db": -6.0,
    "pair_detune_cents": 0.0,
    "strum_mode": 1.0,        # 1 is triggered
    "capo": 0.0,
    "reference_hz": 440.0,
    "bend_range": 2.0,
    "release_mute": 0.5,
    "variation": 0.0,
}

# Members in downstroke order, bass-side course first, and the index of the primary member.
MODELS = {
    "steel6": {
        "courses": [[40], [45], [50], [55], [59], [64]],
        "primary": [0, 0, 0, 0, 0, 0],
    },
    "steel12": {
        "courses": [[52, 40], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]],
        "primary": [1, 1, 1, 1, 0, 0],
    },
}


def primary_keys(model):
    m = MODELS[model]
    return [course[p] for course, p in zip(m["courses"], m["primary"])]


def course_offsets(courses):
    """Onset of each course inside one stroke: first at 0, last at the full spread, evenly
    spaced and rounded to whole samples (round half away from zero)."""
    return [int(STRUM_SAMPLES * c / (courses - 1) + 0.5) for c in range(courses)]


def header(name, model, duration_samples, cadence, after_measure):
    """The first line of a list. `cadence` and `after_measure` say what that list does, so a
    measurement runner cannot infer a stroke repetition or a tail the list does not have."""
    m = MODELS[model]
    h = {
        "fixture": name,
        "model": model,
        "rate_hz": RATE_HZ,
        "block_frames": BLOCK_FRAMES,
        "measurement": "[0, duration_samples)",
        "duration_samples": duration_samples,
        "after_measure": after_measure,
        "seed": SEED,
        "timing_mode": "natural",
        "courses_open_midi": m["courses"],
        "primary_member": m["primary"],
        "pair_samples": PAIR_SAMPLES,
        "velocity_curve": "flat",
        "retake_fade_ms": RETAKE_FADE_MS,
        "humanisation": "off",
        "excitations_per_stroke": sum(len(c) for c in m["courses"]),
        "controls_initial": CONTROLS,
    }
    h.update(cadence)
    return h


SUSTAIN_CADENCE = {
    "stroke": "down",
    "stroke_course_offsets_samples": course_offsets(6),
    "stroke_every_samples": EVERY_SAMPLES,
    "strokes": 240,
    "first_stroke_samples": 0,
}
SUSTAIN_AFTER = "releases at duration_samples: render that block unmeasured, or reset"
SINGLE_CADENCE = {
    "stroke": "down",
    "stroke_course_offsets_samples": course_offsets(6),
    "strokes": 1,
    "first_stroke_samples": 0,
}
SINGLE_AFTER = "no releases: the strings ring past duration_samples; reset there"
EMAJOR_CADENCE = {
    "stroke": "down at 0, up at 72000",
    "per_string_samples": 20 * RATE_HZ // 1000,
    "strokes": [
        {"stroke": "down", "at_samples": 0, "order": "bass course first"},
        {"stroke": "up", "at_samples": 72000, "order": "treble course first"},
    ],
}
EMAJOR_AFTER = "damped by CC120 at 144000 inside the window; no releases; reset at duration_samples"


def note_on(key):
    return {"event": "note_on", "channel": 0, "key": key, "note_id": None, "velocity": 1.0,
            "course": None, "stroke": "down", "gesture": "pick"}


def note_off(key):
    return {"event": "note_off", "channel": 0, "key": key, "note_id": None, "velocity": 0.0}


def sustain(name, model):
    keys = primary_keys(model)
    # In triggered mode a note_on sets a held target and does not sound; the stroke sweeps it.
    # So the keys and CC64 go down first, on sample 0, and the first stroke follows on the same
    # sample, which is the tie rule (host gestures before strum strokes).
    stroke_times = [k * EVERY_SAMPLES for k in range(0, DURATION_SAMPLES // EVERY_SAMPLES)]
    lines = [header(name, model, DURATION_SAMPLES, SUSTAIN_CADENCE, SUSTAIN_AFTER)]
    lines += [dict(t=0, **note_on(key)) for key in keys]
    lines.append({"t": 0, "event": "cc", "channel": 0, "cc": 64, "value": 127})
    lines += [{"t": t, "event": "strum", "stroke": "down"} for t in stroke_times]
    lines += [dict(t=DURATION_SAMPLES, **note_off(key)) for key in keys]
    lines.append({"t": DURATION_SAMPLES, "event": "cc", "channel": 0, "cc": 64, "value": 0})
    return lines


def single_strum(model):
    """One downstroke on the open courses with the pedal held, then ten seconds of ring.
    This is the headroom fixture: validation.md wants a velocity-1 full strum below -1 dBFS.
    The list has no releases."""
    name = f"{model}-single-strum"
    keys = primary_keys(model)
    lines = [header(name, model, TAIL_S * RATE_HZ, SINGLE_CADENCE, SINGLE_AFTER)]
    lines += [dict(t=0, **note_on(key)) for key in keys]
    lines.append({"t": 0, "event": "cc", "channel": 0, "cc": 64, "value": 127})
    lines.append({"t": 0, "event": "strum", "stroke": "down"})
    return lines


def emajor():
    """A fretted E major on the six-string in direct mode: a downstroke at 20 ms per string, an
    upstroke restrum at 1.5 s, all sound off at 3 s, 4 s in all, strength 0.7. On this voicing the
    mic and piezo stems measured about 3 dB apart against 0.2 dB on the open single strum, so
    the stem-match tolerance has to cover both."""
    name, model = "steel6-emajor-07", "steel6"
    keys = [40, 47, 52, 56, 59, 64]                 # E major, frets 0 2 2 1 0 0
    per_string = 20 * RATE_HZ // 1000               # 960 samples
    restrum, damp = 72_000, 144_000
    lines = [header(name, model, 4 * RATE_HZ, EMAJOR_CADENCE, EMAJOR_AFTER)]
    lines[0]["controls_initial"] = dict(CONTROLS, strum_mode=0.0, strum_ms=0.0, piezo_mix=0.5)
    lines[0]["description"] = (
        "direct mode: downstroke 20 ms per string from sample 0, upstroke from sample 72000 in "
        "reverse order, CC120 at 144000; velocity 0.7"
    )
    lines += [dict(t=i * per_string, **dict(note_on(k), velocity=0.7)) for i, k in enumerate(keys)]
    lines += [dict(t=restrum + i * per_string, **dict(note_on(k), velocity=0.7, stroke="up"))
              for i, k in enumerate(reversed(keys))]
    lines.append({"t": damp, "event": "cc", "channel": 0, "cc": 120, "value": 0})
    return lines


def check(name, lines):
    """What the lists must satisfy to be playable.
    An open-chord list: indexing each course by its primary gives the note_on sequence.
    A fretted performance: each of its first notes lies within the fret range of its course.
    In both: velocities inside 0..1, CC bytes below 128, times never decreasing, and the
    releases where the header says."""
    h = lines[0]
    prim = [c[p] for c, p in zip(h["courses_open_midi"], h["primary_member"])]
    ons = [e["key"] for e in lines[1:] if e["event"] == "note_on"]
    assert len(h["primary_member"]) == len(h["courses_open_midi"])
    assert h["controls_initial"]["variation"] == 0.0
    for e in lines[1:]:
        if "velocity" in e:
            assert 0.0 <= e["velocity"] <= 1.0, e
        if e["event"] == "cc":
            assert e["cc"] < 128 and e["value"] < 128, e
    ts = [e["t"] for e in lines[1:]]
    assert ts == sorted(ts), name
    end = h["duration_samples"]
    if "description" in h:
        # A fretted performance: damped with CC120 inside the window, no note-offs.
        for key, open_midi in zip(ons[:len(prim)], prim):
            assert 0 <= key - open_midi <= 20, (name, key, open_midi)
        assert all(t < end for t in ts), name
        return
    assert prim == ons, (name, prim, ons)
    for e in lines[1:]:
        release = e["event"] == "note_off" or (e["event"] == "cc" and e["cc"] == 64 and e["value"] == 0)
        # Attacks and the pedal-down sit inside the window; releases sit on its last sample plus one.
        assert (e["t"] == end) if release else (e["t"] < end), e


def rust(name, lines):
    """The events as Timed<AcousticEvent> literals, for the validity check against the contract."""
    out = [f"// {name}: generated by make_sustain_fixtures.py. Shape: AcousticEvent in wingfret-acoustic-def.",
           f"pub const {name.upper().replace('-', '_')}: [Timed<AcousticEvent>; {len(lines) - 1}] = ["]
    for e in lines[1:]:
        t = e["t"]
        if e["event"] == "note_on":
            stroke = "Stroke::Up" if e.get("stroke") == "up" else "Stroke::Down"
            ev = (f"AcousticEvent::NoteOn {{ note: Note {{ channel: {e['channel']}, key: {e['key']}, "
                  f"note_id: None }}, velocity: {e['velocity']}, course: None, stroke: {stroke}, "
                  f"gesture: Gesture::Pick }}")
        elif e["event"] == "note_off":
            ev = (f"AcousticEvent::NoteOff {{ target: NoteTarget::Oldest {{ channel: {e['channel']}, "
                  f"key: {e['key']} }}, velocity: 0.0 }}")
        elif e["event"] == "cc":
            ev = f"AcousticEvent::Cc {{ channel: {e['channel']}, cc: {e['cc']}, value: {e['value']} }}"
        elif e["event"] == "strum":
            ev = "AcousticEvent::Strum { stroke: Stroke::Down }"
        else:
            raise ValueError(e)
        out.append(f"    Timed {{ offset_samples: {t}, event: {ev} }},")
    out.append("];")
    return "\n".join(out) + "\n"


def write(name, lines):
    here = os.path.dirname(os.path.abspath(__file__))
    check(name, lines)
    with open(os.path.join(here, f"{name}.events.jsonl"), "w", encoding="utf8") as f:
        for line in lines:
            f.write(json.dumps(line, separators=(", ", ": ")) + "\n")
    with open(os.path.join(here, f"{name}.events.rs"), "w", encoding="utf8") as f:
        f.write(rust(name, lines))


if __name__ == "__main__":
    for name, model in (("steel6-sustain", "steel6"), ("steel12-sustain", "steel12")):
        lines = sustain(name, model)
        write(name, lines)
        h = lines[0]
        times = [e["t"] for e in lines[1:] if e["event"] == "strum"]
        print(f"{name}: {len(lines) - 1} events, {len(times)} strokes from {times[0]} to {times[-1]}, "
              f"course offsets {h['stroke_course_offsets_samples']}")
    for model in ("steel6", "steel12"):
        lines = single_strum(model)
        write(f"{model}-single-strum", lines)
        print(f"{model}-single-strum: {len(lines) - 1} events")
    lines = emajor()
    write("steel6-emajor-07", lines)
    print(f"steel6-emajor-07: {len(lines) - 1} events")
