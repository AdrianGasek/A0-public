"""Compare three native runs with one batch on the same inputs."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess
from time import perf_counter_ns


ROWS = ("[84,2]", "[84,0]", "[84,-3]")
EXPECTED = [42, 0, -28]


def invoke(compiler, root, command, *args):
    result = subprocess.run(
        [str(compiler), command, "examples/ratio.a0", "safe_ratio", *args],
        cwd=root,
        check=True,
        capture_output=True,
        encoding="utf-8",
        timeout=120,
    )
    return json.loads(result.stdout)


def measure(compiler, root, batch):
    start = perf_counter_ns()
    if batch:
        result = invoke(compiler, root, "batch", *ROWS)
        values = [call["value"] for call in result["calls"]]
    else:
        values = [
            invoke(compiler, root, "run", *map(str, json.loads(row)))["value"]
            for row in ROWS
        ]
    elapsed_ms = (perf_counter_ns() - start) / 1_000_000
    if values != EXPECTED:
        raise ValueError(f"Expected {EXPECTED}, got {values}")
    return elapsed_ms


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("--samples", type=int, default=5)
    options = parser.parse_args()
    if options.samples < 1:
        parser.error("--samples must be positive")

    compiler = options.compiler.resolve(strict=True)
    root = Path(__file__).resolve().parents[1]
    samples = {False: [], True: []}
    for index in range(options.samples):
        order = (False, True) if index % 2 == 0 else (True, False)
        for batch in order:
            samples[batch].append(measure(compiler, root, batch))

    print(json.dumps({
        "samples_per_mode": options.samples,
        "values": EXPECTED,
        "separate_runs_median_ms": round(median(samples[False]), 3),
        "batch_median_ms": round(median(samples[True]), 3),
    }, indent=2))


if __name__ == "__main__":
    main()
