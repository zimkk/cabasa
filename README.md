# Cabasa

**Agents you can leave running.** They stop at the budget you set, they ask before they do what you didn't allow, and they pick up where they were when the machine dies.

Cabasa is a framework for agents that act: that pay, send, change files and open tickets while nobody watches. It is a small library with no dependencies but OpenSSL, for Rust, and for [Rattle](https://github.com/anthropics/rattle), Anthropic's verified language.

```rust
let agent = Agent::new(Anthropic::from_env("claude-opus-5-6")?)
    .instructions("You settle tickets of a kettle shop.")
    .tool(look_up_order)                                    // reads run at once
    .tool(refund)                                           // writes ask a person
    .policy(Policy::parse(include_str!("policy.json"))?)    // unless this allows them
    .limits(Limits::new().turns(20).dollars(0.50))          // checked before the money is spent
    .build()?;

let mut run = agent.start(Journal::at("runs/ticket-1042.jsonl")?)?;    // one file is the whole record
let outcome = run.say("My kettle, order 1042, came broken.")?;
```

> **Status: 0.1, a first version.** It passes its tests against the real Claude API, but nobody has used it in earnest yet, and Rattle itself is a research preview. Start with something that you can afford to get wrong.

## Why another one

Ask people who run agents what went wrong, and you hear the same few things: it looped all night and the bill came in the morning, it did something nobody had allowed, it crashed halfway and nobody knew what it had done, or an update of the framework broke it. Cabasa is built around those.

| What goes wrong | What Cabasa does |
|---|---|
| It spends too much | Sets aside the most that a request can cost before it goes out. What doesn't fit isn't sent. One budget can cover a run, a day or many machines |
| It does what it shouldn't | Each call passes a [policy](docs/policy.md) that your security team can own: allow, ask or deny, by tool and by input. A denial always wins |
| It crashes halfway | Each step is in a journal before it happens. Start the program again, and it goes on. A payment that was cut off isn't repeated without a person's word |
| Nobody knows why it did that | `cabasa show`, `verify`, `runs` and `trace` read the same journal, whose records are chained by hashes. A run that went wrong becomes a test with `Script::from_journal` |
| It breaks with every update | There is nothing below it to break: no packages, no code generation, no async runtime |

The first two aren't promises of a loop that means well. A small core decides on every request and every call, and it is **proved**: its rules hold for every possible sequence of steps, and Rattle's compiler checked its code against them. [docs/safety.md](docs/safety.md) says exactly what is proved, what is only tested, and what you have to trust.

## Is it for you

**Yes,** if an agent of yours touches money, customers or production, if it has to run unattended, or if someone will ask you afterwards what it did. One developer can start with one file, and a company can put many processes on one folder.

**No,** if you want hundreds of ready integrations, a visual editor or Python. LangChain and its kind have those. If you only want a chat with a model, you need no framework.

## Try it in a minute

You need Rust 1.89 or later, and OpenSSL 3 with its headers (`libssl-dev`, `openssl-devel`, `openssl@3` from Homebrew, or on Windows `winget install ShiningLight.OpenSSL.Dev`). This needs no API key:

```sh
git clone https://github.com/zimkk/cabasa && cd cabasa
cargo run --example offline                                  # an agent wants to pay a refund, and stops to ask
cargo run --bin cabasa -- waiting offline.jsonl              # what it wants to do
cargo run --bin cabasa -- approve offline.jsonl 2.1          # you agree
cargo run --example offline                                  # a new process goes on from there
cargo run --bin cabasa -- verify offline.jsonl               # check the whole record
```

Then start your own. It comes with a chat, two tools, a journal and a test:

```sh
cargo install cabasa                                         # or from this folder: cargo install --path .
cabasa new hello && cd hello
cargo test                                                   # still no key
export ANTHROPIC_API_KEY=...
cargo run
```

For a project that you have already, `cargo add cabasa` is enough.

## Grow with it

- **[One file](src/bin/start/main.rs.txt)** is what `cabasa new` gives you: tools, limits, and a question in the terminal before it pays.
- **[A team of agents](examples/team.rs):** a cheap model reads, a strong one decides, and all draw on one limit.
- **[A desk that works alone](examples/desk.rs):** a folder of tickets, a policy, a budget for the day, approvals from the command line, and as many processes as you like. Kill it whenever you want. We killed ten processes over 120 tickets, with a stand-in for the model: every refund was paid, and none twice. With Claude Opus 5.6, two kills over 6 tickets gave the same.

## What is in it

| | |
|---|---|
| **Models** | Claude, any server with the OpenAI chat format (also local ones), or your own `Model`. A backup answers when the first is down |
| **Tools** | Closures with typed fields, checked before they run. Reads run side by side. Ready-made ones for files, for commands and for searching the web |
| **MCP** | Tools of MCP servers, over HTTP or as programs, with sign-in for people and for machines, and pinning against changed tools |
| **Approvals** | In the terminal, or days later from another process |
| **Sub-agents** | An agent is a tool of another, with its own model, policy and share of the limits |
| **Long runs** | A conversation that gets too long is replaced by the model's own notes. Stop a run at any moment, and go on later |
| **Answers** | JSON that fits your schema, and your own checks. A wrong answer goes back to the model with the reason |
| **Input** | Text, pictures and PDF documents |
| **Traces** | A journal turns into an OpenTelemetry trace, at no cost to the run |
| **Tests** | `Script` stands in for a model, by hand or from a recorded run |

## What it costs to run

The same task with a real model: look up a customer's three orders and shipments, with a manual of 6,000 tokens. Claude Haiku 5.5, 20 times each, everyone right every time.

| | Cost of 1,000 tasks | Seconds a task |
|---|---|---|
| **Cabasa** | **$0.66** | 4.3 |
| LangGraph, told to cache | $0.67 | 5.4 |
| Pydantic AI, told to cache | $0.67 | 4.2 |
| Loop by hand on the Python SDK | $3.08 | 4.1 |
| LangGraph | $3.10 | 5.8 |
| Pydantic AI | $3.16 | 4.1 |

Most of the time goes to the model, so no framework makes one task much faster. The money is another matter: Cabasa caches what repeats without being told to, also between runs.

The framework's own share, against a model that answers at once:

| | Cabasa, journal on disk | Python SDK, no framework | LangGraph | Pydantic AI |
|---|---|---|---|---|
| Start, and one question with a tool call | 4 ms | 1,605 ms | 2,330 ms | 2,345 ms |
| Each turn, over 100 turns | 0.13 ms | 3.28 ms | 8.56 ms | 13.88 ms |
| 200 runs at once, 1.2 s at best | 1.27 s | 4.61 s | 8.37 s | 13.14 s |
| Peak memory of those | 23 MB | 110 MB | 163 MB | 171 MB |

[docs/benchmarks.md](docs/benchmarks.md) has the method and its limits.

## Read on

- [Guide](docs/guide.md): everything you can do, with code
- [Policies](docs/policy.md): the file format
- [Safety](docs/safety.md): what is proved, what is tested, what is trusted
- [Benchmarks](docs/benchmarks.md), [architecture](docs/architecture.md) and the journal's format
- [Cabasa and Rattle](docs/rattle.md): building and proving it with Rattle, and related projects
- [Roadmap](docs/roadmap.md), with what we left out on purpose, and [changes](CHANGELOG.md)
- How to [contribute](CONTRIBUTING.md) or [report a security problem](SECURITY.md)

`./test.sh` runs all checks.

## License

Apache 2.0.
