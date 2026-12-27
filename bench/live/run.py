"""Has several frameworks answer the same questions with a real model, and prints a Markdown table.

`ANTHROPIC_API_KEY=... python bench/live/run.py [model] [runs]`, with a Python that has langchain, langchain-anthropic
and pydantic-ai-slim[anthropic]. Build first: `cargo build --release --examples`. BENCH_BEFORE can name another build's
`bench_live` to compare with. With claude-haiku-5-5 it costs a few cents.
"""

import os
import statistics
import subprocess
import sys
import tempfile
import time

here = os.path.dirname(os.path.abspath(__file__))
model = sys.argv[1] if len(sys.argv) > 1 else "claude-haiku-5-5"
runs = sys.argv[2] if len(sys.argv) > 2 else "8"
# Dollars for a million tokens: new input, written to the cache, read from it, and output.
price = {"claude-haiku-5-5": (0.1, 0.125, 0.01, 0.5), "claude-sonnet-5-6": (2, 2.5, 0.1, 10)}[model]

# About 6,000 tokens, as the instructions of a real support agent can have.
manual = "You answer customers of a kettle shop, by the manual below. Be short.\n\n" + "\n".join(
    f"{i}. When a customer asks about case {i}, look up the order first, name its number, and never promise a date "
    f"that no tool gave. Case {i} needs form {i * 37 % 1000}."
    for i in range(1, 130)
)
file = tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False)
file.write(manual)
file.close()

built = os.path.join(here, "..", "..", "target", "release", "examples", "bench_live")
agents = {
    "Cabasa": [built],
    "Loop by hand, Python SDK": [sys.executable, f"{here}/plain.py"],
    "LangGraph": [sys.executable, f"{here}/langgraph_agent.py"],
    "LangGraph, told to cache": [sys.executable, f"{here}/langgraph_agent.py"],
    "Pydantic AI": [sys.executable, f"{here}/pydantic_agent.py"],
    "Pydantic AI, told to cache": [sys.executable, f"{here}/pydantic_agent.py"],
}
if os.environ.get("BENCH_BEFORE"):
    agents["Cabasa before"] = [os.environ["BENCH_BEFORE"]]

env = {**os.environ, "BENCH_MANUAL": file.name}
# The name goes in front of the instructions, so that no agent finds in the cache what another put there.
children = {
    name: subprocess.Popen(
        [*command, f"[{name} {time.time()}]", model, runs],
        env={**env, "BENCH_CACHE": "yes"} if "told" in name else env,
        stdout=subprocess.PIPE,
        text=True,
    )
    for name, command in agents.items()
}
print("| | Seconds a task (fastest to slowest) | Right | Requests | New input | Written | Read from the cache | Output | Cost of 1,000 tasks |")
print("|---|---|---|---|---|---|---|---|---|")
for name, child in children.items():
    rows = [[float(x) for x in line.split()] for line in child.communicate()[0].splitlines()]
    if child.returncode or not rows:
        print(f"| {name} | failed |")
        continue
    times = sorted(row[0] for row in rows)
    seconds = f"{statistics.median(times):.1f} ({times[0]:.1f} to {times[-1]:.1f})"
    right = int(sum(row[1] for row in rows))
    mean = [statistics.mean(row[i] for row in rows) for i in range(2, 7)]
    cost = sum(count * each for count, each in zip(mean[1:], price)) / 1e6 * 1000
    cells = " | ".join(f"{value:,.0f}" for value in mean[1:])
    print(f"| {name} | {seconds} | {right} of {len(rows)} | {mean[0]:.1f} | {cells} | ${cost:.2f} |")
