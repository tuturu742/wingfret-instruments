"""Measure the F00 electric fixtures on Linux. Run from a clean checkout."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def read(path):
    try:
        return path.read_text().strip()
    except FileNotFoundError:
        return "unknown"


def logical_cpus(spec):
    for group in spec.split(","):
        bounds = group.split("-")
        yield from range(int(bounds[0]), int(bounds[-1]) + 1)


def counters(cpus):
    result = {}
    for line in Path("/proc/stat").read_text().splitlines():
        name, *values = line.split()
        if name.startswith("cpu") and name[3:].isdigit() and int(name[3:]) in cpus:
            ticks = list(map(int, values[:8]))  # guest time already included in user/nice
            result[int(name[3:])] = (sum(ticks), ticks[3] + ticks[4])
    return result


def measure(binary, args, siblings):
    before = counters(siblings)
    load = os.getloadavg()
    freq = Path(f"/sys/devices/system/cpu/cpu{args.cpu}/cpufreq/scaling_cur_freq")
    samples = []
    cmd = ["taskset", "-c", str(args.cpu), binary, args.model, str(args.rate)]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True) as worker:
        while True:
            try:
                output, _ = worker.communicate(timeout=1)
                break
            except subprocess.TimeoutExpired:
                value = read(freq)
                if value.isdigit():
                    samples.append(int(value))
        if worker.returncode:
            raise subprocess.CalledProcessError(worker.returncode, cmd)
    after = counters(siblings)
    busy = {}
    for cpu in before.keys() & after.keys():
        total, idle = before[cpu]
        elapsed = after[cpu][0] - total
        if elapsed > 0:
            busy[cpu] = 1 - (after[cpu][1] - idle) / elapsed
    return {**json.loads(output), "frequency_samples_khz": samples,
            "load_before": load, "load_after": os.getloadavg(), "busy_fraction": busy}


def machine(cpu):
    base = Path(f"/sys/devices/system/cpu/cpu{cpu}")
    processors = Path("/proc/cpuinfo").read_text().strip().split("\n\n")
    fields = [dict(tuple(v.strip() for v in line.split(":", 1))
                   for line in block.splitlines() if ":" in line) for block in processors]
    record = next(row for row in fields if row.get("processor") == str(cpu))
    core_type = read(base / "topology/core_type")
    for kind in ("core", "atom"):
        cpus = Path(f"/sys/devices/cpu_{kind}/cpus")
        if cpus.exists() and cpu in logical_cpus(read(cpus)):
            core_type = kind
    siblings = read(base / "topology/thread_siblings_list")
    return {
        "os": platform.platform(),
        "cpu": cpu,
        "cpu_model": record.get("model name", platform.machine()),
        "core": read(base / "topology/core_id"),
        "socket": read(base / "topology/physical_package_id"),
        "core_type": core_type,
        "thread_siblings": list(logical_cpus(siblings)) if siblings != "unknown" else [cpu],
        "energy_performance_preference": read(base / "cpufreq/energy_performance_preference"),
        "governor": read(base / "cpufreq/scaling_governor"),
        "rustc": command("rustc", "-vV"),
        "rustflags": os.getenv("CARGO_ENCODED_RUSTFLAGS", os.getenv("RUSTFLAGS", "")),
        "profile": "release",
        "sha": command("git", "rev-parse", "HEAD"),
    }


def assess(runs, rate, frames):
    p99 = [r["p99_us"] for r in runs]
    middle = statistics.median(p99)
    spread = (max(p99) - min(p99)) / middle
    worst = max(r["max_us"] for r in runs)
    deadline = 1e6 * frames / rate
    meets = not any(r["missed_deadlines"] for r in runs)
    if rate == 48000:
        meets &= middle < deadline * 0.25 and worst < deadline * 0.75
    else:
        meets &= worst < deadline * 0.9
    return {
        "deadline_us": deadline,
        "median_p99_us": middle,
        "p99_spread": spread,
        "worst_us": worst,
        "meets_timing_targets": meets,
        "baseline": "inconclusive" if spread > 0.03 else "stable",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, required=True)
    parser.add_argument("--model", choices=["wren", "noctule", "vesper"], required=True)
    parser.add_argument("--rate", type=int, choices=[48000, 96000], default=48000)
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0):
        parser.error("choose an available CPU")
    os.chdir(Path(__file__).resolve().parents[1])
    fixture = Path(f"fixtures/electric/a0a/{args.model}-sustain.events.jsonl")
    if not fixture.is_file():
        parser.error(f"missing fixture {fixture}")
    lock = Path(command("git", "rev-parse", "--path-format=absolute", "--git-common-dir"))
    with (lock / "bench.lock").open("a") as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        if command("git", "status", "--porcelain", "--untracked-files=no"):
            sys.exit("commit tracked changes before recording a baseline")
        subprocess.run([sys.executable, str(fixture.parent / "make_fixtures.py"), "--check"],
                       check=True, stdout=sys.stderr)
        info = machine(args.cpu)
        frames = 128 if args.rate == 48000 else 32
        info.update(fixture=str(fixture), fixture_sha256=hashlib.sha256(fixture.read_bytes()).hexdigest(),
                    rate_hz=args.rate, frames=frames, warmup_s=10, run_s=60)
        build = command("cargo", "build", "--locked", "--release", "-p", "wingfret-cli",
                        "--example", "callback_cost", "--message-format=json-render-diagnostics")
        artifacts = (json.loads(line) for line in build.splitlines())
        binary, = (m["executable"] for m in artifacts if m["reason"] == "compiler-artifact"
                   and m["target"]["name"] == "callback_cost" and m["executable"])
        result = measure(binary, args, info["thread_siblings"])
        result["steady_state"] = assess([r["steady_state"] for r in result["runs"]], args.rate, frames)
        print(json.dumps({**info, **result, **assess(result["runs"], args.rate, frames)}, indent=2))


if __name__ == "__main__":
    main()
