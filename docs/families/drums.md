# F02 · Wingfret Drums

Build an expressive acoustic kit for live pads and programmed grooves. Start with
kick, snare, toms, continuous hi-hat, ride and crash.

## Sound and performance

Map stick impulse and strike radius to damped membrane modes and shell radiation.
Couple the snare-side head to a bounded wire collision model. Use two interacting hat
plates and a separate nonlinear plate experiment for cymbal wash. Reuse impact timing
and modal filters only after profiling overlapping tails.

Offer a General MIDI compatible map, velocity, CC4 pedal travel, foot chick and splash,
edge and bell zones and pressure choke. Optional limb scheduling prevents impossible
overlaps while direct pad mode preserves timing. Draw overhead wing arcs around playable
zones. Offer Dry Studio and Open Room mixes with close, overhead and room stems.

## Feasibility and delivery

P1 sweeps pedal travel during rolls and compares wire-on and wire-off decay and chick
timing to permitted isolated hits. Test 32 ringing hits and repeated chokes without
stale tails or clicks. P2 compares one plate against a reduced modal bank for spectral
spread, velocity-dependent decay and CPU. Cap the study at four concurrent plates.

Promote kick, snare and hat to a playable groove first. Add toms and cymbals after
independent listening to ride patterns and crashes. Defer the full kit if plate tails
sound static. Verify overhead time alignment, mono sum and all choke groups.

Apply the [shared architecture](../platform/architecture.md) and
[measurement, listening and release gates](../platform/validation.md).
Return to the [catalogue](../platform/README.md).
