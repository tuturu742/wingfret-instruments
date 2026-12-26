# Electric engine callback timing

On Linux, use a clean checkout with Python 3.11 or newer and taskset. Choose an available
logical CPU and keep its sibling quiet. Keep reports outside Git. For example, on CPU 2:

```sh
for model in wren noctule vesper; do
    for rate in 48000 96000; do
        python3 scripts/callback-cost.py --cpu 2 --model "$model" --rate "$rate" \
            > "/tmp/$model-$rate.json" || exit 1
    done
done
```

The runner takes the shared Git benchmark lock, validates the [electric fixtures](../fixtures/electric/a0a/README.md)
and builds the release worker. It pins the worker to the selected CPU. The worker renders
10 seconds of warmup audio, then creates a fresh engine for each of five 60-second performances.
These durations are audio time. The worker renders continuously without sleeping.
At 48 kHz it measures 128 frames per callback. At 96 kHz it doubles each literal event's
sample index and measures 32 frames per callback.

The timer covers dispatch into the engine's queue and rendering the direct output. It excludes
file parsing, setup, resets, output checks and statistics. It also excludes the plugin host,
amp and cabinet. The timer never runs inside the engine. Each run reports the median and
nearest-rank 99th percentile in microseconds, maximum, missed deadlines, maximum simultaneously
sounding strings, latency in samples and absolute peak. Peak resident memory covers the
whole worker process in KiB. Core type and governor are unknown where Linux omits them.
The report includes the release profile and environment compiler flags. Keep the same build
configuration when comparing commits.

## Reading the result

- A callback at or beyond its deadline counts as a miss. Investigate every miss.
- At 48 kHz the median of the five p99s must be below 25% of the deadline and the worst
  callback below 75%. At 96 kHz the worst must stay below 90%. Both require zero misses.
- Spread is the range of the five p99s divided by their median. Above 3% the baseline is
  inconclusive. Keep every run, check other load and repeat under quieter conditions.
  Stability alone says nothing about meeting deadlines.
- Before moving shared DSP, compare like fixtures on the same core. Block extraction if
  the median p99 increase exceeds both 15 µs and the larger of 5% or three times baseline
  spread. Timing targets are local diagnostics. CI checks the statistics and the fixture
  playback without requiring any timing threshold.
