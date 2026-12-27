"""Compares Cabasa with LangGraph, Pydantic AI and a loop by hand, all against bench/mock.rs.

`python bench/run.py`, with a Python that has langgraph, langchain-anthropic and pydantic-ai-slim[anthropic]. Build first:
`cargo build --release --examples`. Prints a Markdown table of medians.
"""

import json
import os
import resource
import statistics
import subprocess
import sys
import tempfile
import time

here = os.path.dirname(os.path.abspath(__file__))
built = os.path.join(here, "..", "target", "release", "examples")
env = {**os.environ, "NO_PROXY": "127.0.0.1", "LANGSMITH_TRACING": "false"}


def measure(command):
    """Gives the whole time, the time of the runs, the CPU time and the peak memory in MB."""
    begun = time.perf_counter()
    child = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    inner = float(child.stdout.read().split()[-1])
    _, status, usage = os.wait4(child.pid, 0)
    assert status == 0, command
    return time.perf_counter() - begun, inner, usage.ru_utime + usage.ru_stime, usage.ru_maxrss / 1024


def agents(url, turns, runs):
    args = [url, str(turns), str(runs)]
    folder = tempfile.mkdtemp()
    return {
        "Cabasa": [f"{built}/bench_agent", *args],
        "Cabasa, journal on disk": [f"{built}/bench_agent", *args, folder],
        "Loop by hand, Python SDK": [sys.executable, f"{here}/plain_agent.py", *args],
        "LangGraph": [sys.executable, f"{here}/langgraph_agent.py", *args],
        "LangGraph, checkpoints in memory": [sys.executable, f"{here}/langgraph_agent.py", *args, "memory"],
        "Pydantic AI": [sys.executable, f"{here}/pydantic_agent.py", *args],
    }


def table(title, port, delay, turns, runs, repeats):
    mock = subprocess.Popen([f"{built}/bench_mock", str(port), str(delay)])
    time.sleep(0.3)
    print(f"\n{title}\n\n| | Whole process | Per turn | CPU | Peak memory |\n|---|---|---|---|---|")
    found = {}
    try:
        for _ in range(repeats):
            for name, command in agents(f"http://127.0.0.1:{port}", turns, runs).items():
                found.setdefault(name, []).append(measure(command))
    finally:
        mock.kill()
    for name, all_ in found.items():
        whole, inner, cpu, memory = (statistics.median(column) for column in zip(*all_))
        print(f"| {name} | {whole:.3f} s | {inner / (turns + 1) * 1000:.2f} ms | {cpu:.2f} s | {memory:.0f} MB |")
    return found


resource.setrlimit(resource.RLIMIT_NOFILE, (4096, resource.getrlimit(resource.RLIMIT_NOFILE)[1]))
all_ = [
    table("One question, one tool call. Mostly the time to start.", 42101, 0, 1, 1, 5),
    table("One run of 100 tool calls in a row, model answers at once.", 42102, 0, 100, 1, 3),
    table("200 runs at once of 5 tool calls each, model takes 200 ms a turn (1.2 s at best).", 42103, 200, 5, 200, 3),
]
if len(sys.argv) > 1:
    json.dump(all_, open(sys.argv[1], "w"))
