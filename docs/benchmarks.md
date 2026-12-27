# Benchmarks

## With a real model: what a task costs

An agent of a kettle shop answers when a customer's three orders arrive and what they cost together. It has a manual of about 6,000 tokens as its instructions and three tools that take 300 ms each. That takes four requests: find the orders, look up all three, look up their shipments, answer.

Claude Haiku 5.5, 20 different customers one after the other, on 27 December 2026, on a runner of GitHub. All agents ran at the same time. Tokens are means for one task, at Anthropic's list prices.

| | Seconds, median (fastest to slowest) | Right | New input | Written to the cache | Read from it | Output | 1,000 tasks |
|---|---|---|---|---|---|---|---|
| Cabasa | 4.3 (4.0 to 4.9) | 20 of 20 | 10 | 1,109 | 27,435 | 490 | $0.66 |
| LangGraph, told to cache | 5.4 (5.1 to 6.7) | 20 of 20 | 10 | 1,134 | 27,272 | 506 | $0.67 |
| Pydantic AI, told to cache | 4.2 (4.0 to 4.6) | 20 of 20 | 10 | 1,128 | 27,380 | 504 | $0.67 |
| Loop by hand, Python SDK | 4.1 (4.0 to 4.7) | 20 of 20 | 28,346 | 0 | 0 | 483 | $3.08 |
| LangGraph | 5.8 (5.4 to 6.5) | 20 of 20 | 28,387 | 0 | 0 | 515 | $3.10 |
| Pydantic AI | 4.1 (3.9 to 6.1) | 20 of 20 | 29,198 | 0 | 0 | 485 | $3.16 |

- **The model sets the time.** The differences of a few tenths of a second are mostly chance. Pick a framework by something else.
- **Caching sets the cost.** Cabasa does it by itself. The others do as well once you turn it on, with a middleware or two settings, and their quick starts don't say so.
- An earlier build of Cabasa cached within a run, but not between runs, and took $1.40.
- A cache lasts five minutes from its last use. An agent that runs once an hour saves only what it reads again within its run.

`python bench/live/run.py claude-haiku-5-5 20` runs it, for about 25 cents.

## With a model that answers at once: what the framework takes

What does the framework itself cost? A small server answers as the Claude API does, but at once or after a fixed wait, so everything measured is the client's work. The agent has one tool that adds two numbers.

Measured on 27 December 2026, on 4 virtual cores of an Intel Xeon at 2.30 GHz with Linux. Cabasa 0.1.0 was **built with rustc 1.97.0, not with Rattle**. Against it ran LangGraph 1.3.6 with langchain-anthropic 1.9.3 and Pydantic AI 2.84.0 on Python 3.13, and a loop by hand on Anthropic's Python SDK with no framework. The numbers are medians of 5, 3 and 3 rounds.

One question, one tool call. Mostly the time to start.

| | Whole process | Per turn | CPU | Peak memory |
|---|---|---|---|---|
| Cabasa | 0.003 s | 0.34 ms | 0.00 s | 14 MB |
| Cabasa, journal on disk | 0.004 s | 0.76 ms | 0.00 s | 14 MB |
| Loop by hand, Python SDK | 1.605 s | 61.96 ms | 1.60 s | 95 MB |
| LangGraph | 2.330 s | 36.83 ms | 2.33 s | 131 MB |
| LangGraph, checkpoints in memory | 2.324 s | 37.46 ms | 2.32 s | 131 MB |
| Pydantic AI | 2.345 s | 29.60 ms | 2.35 s | 128 MB |

One run of 100 tool calls in a row, model answers at once.

| | Whole process | Per turn | CPU | Peak memory |
|---|---|---|---|---|
| Cabasa | 0.014 s | 0.12 ms | 0.01 s | 14 MB |
| Cabasa, journal on disk | 0.016 s | 0.13 ms | 0.01 s | 14 MB |
| Loop by hand, Python SDK | 1.815 s | 3.28 ms | 1.81 s | 95 MB |
| LangGraph | 3.167 s | 8.56 ms | 3.15 s | 133 MB |
| LangGraph, checkpoints in memory | 3.351 s | 11.12 ms | 3.34 s | 156 MB |
| Pydantic AI | 3.689 s | 13.88 ms | 3.68 s | 129 MB |

200 runs at once of 5 tool calls each, model takes 200 ms a turn (1.2 s at best).

| | Whole process | Per turn | CPU | Peak memory |
|---|---|---|---|---|
| Cabasa | 1.257 s | 207.89 ms | 0.16 s | 21 MB |
| Cabasa, journal on disk | 1.274 s | 209.49 ms | 0.22 s | 23 MB |
| Loop by hand, Python SDK | 4.611 s | 500.99 ms | 4.14 s | 110 MB |
| LangGraph | 8.368 s | 1015.75 ms | 8.19 s | 163 MB |
| LangGraph, checkpoints in memory | 9.118 s | 1126.97 ms | 8.97 s | 182 MB |
| Pydantic AI | 13.137 s | 1797.89 ms | 12.98 s | 171 MB |

"Per turn" leaves out the time to start. In the last table it includes the model's 200 ms and the wait for other runs.

A Rattle build without proofs was as fast in a first try: 14 to 23 ms for the whole run of 100 tool calls, against 12 to 19 ms with rustc, and 1.29 s against 1.26 s for the 200 runs. Other work ran on the machine at the time.

## Read them with care

- **A real model takes seconds.** Then a few milliseconds for each turn don't matter to one user. They matter for the time to start, as in a command line tool or a serverless function, and for how many runs fit on one machine.
- **Part of the gap is Python's,** as the loop by hand shows. LangGraph adds the rest, and does things for it that Cabasa doesn't, such as graphs, stores and integrations.
- The Python agents ran in one process with asyncio, which uses one core. Several processes would use more, with the memory of each.
- LangGraph's checkpoints were in memory, and Cabasa's journal was on the disk. So the journal does more there.
- We chose the comparison and wrote both sides. Check it: `cargo build --release --examples && python bench/run.py`.
