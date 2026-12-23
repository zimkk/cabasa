# Benchmarks

What does the framework itself cost? A small server answers as the Claude API does, but at once or after a fixed wait, so everything measured is the client's work. The agent has one tool that adds two numbers.

Measured on 23 December 2026, on 4 virtual cores of an Intel Xeon at 2.30 GHz with Linux. Cabasa 0.1.0 was **built with rustc 1.97.0, not with Rattle**. Against it ran LangGraph 1.3.6 with langchain-anthropic 1.9.3 on Python 3.13, and a loop by hand on Anthropic's Python SDK with no framework. The numbers are medians of 5, 3 and 3 rounds.

One question, one tool call. Mostly the time to start.

| | Whole process | Per turn | CPU | Peak memory |
|---|---|---|---|---|
| Cabasa | 0.003 s | 0.36 ms | 0.00 s | 14 MB |
| Cabasa, journal on disk | 0.004 s | 0.79 ms | 0.00 s | 14 MB |
| Loop by hand, Python SDK | 1.230 s | 56.80 ms | 1.23 s | 94 MB |
| LangGraph | 1.804 s | 28.26 ms | 1.78 s | 131 MB |
| LangGraph, checkpoints in memory | 1.771 s | 29.07 ms | 1.77 s | 131 MB |

One run of 100 tool calls in a row, model answers at once.

| | Whole process | Per turn | CPU | Peak memory |
|---|---|---|---|---|
| Cabasa | 0.012 s | 0.09 ms | 0.01 s | 14 MB |
| Cabasa, journal on disk | 0.013 s | 0.11 ms | 0.01 s | 14 MB |
| Loop by hand, Python SDK | 1.475 s | 2.87 ms | 1.47 s | 95 MB |
| LangGraph | 2.540 s | 5.95 ms | 2.52 s | 133 MB |
| LangGraph, checkpoints in memory | 2.726 s | 8.24 ms | 2.71 s | 156 MB |

200 runs at once of 5 tool calls each, model takes 200 ms a turn (1.2 s at best).

| | Whole process | Per turn | CPU | Peak memory |
|---|---|---|---|---|
| Cabasa | 1.265 s | 208.20 ms | 0.17 s | 20 MB |
| Cabasa, journal on disk | 1.269 s | 209.54 ms | 0.20 s | 22 MB |
| Loop by hand, Python SDK | 4.004 s | 466.10 ms | 3.58 s | 110 MB |
| LangGraph | 7.314 s | 904.43 ms | 7.06 s | 163 MB |
| LangGraph, checkpoints in memory | 8.158 s | 1029.90 ms | 7.88 s | 184 MB |

"Per turn" leaves out the time to start. In the last table it includes the model's 200 ms and the wait for other runs.

A Rattle build without proofs was as fast in a first try: 14 to 23 ms for the whole run of 100 tool calls, against 12 to 19 ms with rustc, and 1.29 s against 1.26 s for the 200 runs. Other work ran on the machine at the time.

## Read them with care

- **A real model takes seconds.** Then a few milliseconds for each turn don't matter to one user. They matter for the time to start, as in a command line tool or a serverless function, and for how many runs fit on one machine.
- **Part of the gap is Python's,** as the loop by hand shows. LangGraph adds the rest, and does things for it that Cabasa doesn't, such as graphs, stores and integrations.
- LangGraph ran in one process with asyncio, which uses one core. Several processes would use more, with the memory of each.
- LangGraph's checkpoints were in memory, and Cabasa's journal was on the disk. So the journal does more there.
- We chose the comparison and wrote both sides. Check it: `cargo build --release --examples && python bench/run.py`.
