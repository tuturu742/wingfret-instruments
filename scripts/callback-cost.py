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


def machine(cpu):
    base = Path(f"/sys/devices/system/cpu/cpu{cpu}")
    processors = Path("/proc/cpuinfo").read_text().strip().split("\n\n")
    fields = [dict(tuple(v.strip() for v in line.split(":", 1))
                   for line in block.splitlines() if ":" in line) for block in processors]
    record = next(row for row in fields if row.get("processor") == str(cpu))
    core_type = read(base / "topology/core_type")
    for kind in ("core", "atom"):
        cpus = Path(f"/sys/devices/cpu_{kind}/cpus")
        if cpus.exists():
            for group in read(cpus).split(","):
                bounds = group.split("-")
                if int(bounds[0]) <= cpu <= int(bounds[-1]):
                    core_type = kind
    return {
        "os": platform.platform(),
        "cpu": cpu,
        "cpu_model": record.get("model name", platform.machine()),
        "core": read(base / "topology/core_id"),
        "socket": read(base / "topology/physical_package_id"),
        "core_type": core_type,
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
        subprocess.run(["cargo", "build", "--locked", "--release", "-p", "wingfret-cli",
                        "--example", "callback_cost"], check=True)
        meta = json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))
        binary = Path(meta["target_directory"]) / "release/examples/callback_cost"
        result = json.loads(command("taskset", "-c", str(args.cpu), str(binary), args.model, str(args.rate)))
        print(json.dumps({**info, **result, **assess(result["runs"], args.rate, frames)}, indent=2))


if __name__ == "__main__":
    main()
