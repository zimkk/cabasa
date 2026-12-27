# Cabasa

Cabasa is an agent framework whose limits and approvals hold. It is made for [Rattle](https://github.com/anthropics/rattle), Anthropic's verified language, and the same source also builds with an ordinary Rust compiler.

Most agent frameworks treat a budget or an approval as a feature of the loop. In Cabasa a small core decides on every model request and every tool call, and nothing else may. Its code is proved by Rattle's compiler, and its rules hold for every possible sequence of steps:

- A run never commits more than its limits on turns, tool calls, tokens and money.
- A tool starts only if the policy allowed the call or a person approved it. Each grant is good for one start, unless you marked the tool as safe to repeat.
- A denial wins over every other rule, in any order.
- If a crash cuts off a call that can't be repeated, a person has to decide before it runs again.

[docs/safety.md](docs/safety.md) says exactly what is proved, what is only tested, and what you have to trust.

> **Status: 0.1, a first version.** Rattle itself is a research preview, and its authors say not to deploy it. Cabasa passes its tests against the real Claude API, but nobody has used it in earnest yet. Try it, but don't hand it anything that matters yet.

## Try it in a minute

This uses the Rust compiler. [Cabasa and Rattle](docs/rattle.md) shows the build with Rattle.

You need Linux or macOS, Rust 1.89 or later, and OpenSSL 3 with its headers (`libssl-dev`, `openssl-devel`, or `openssl@3` from Homebrew). Windows works through WSL. This needs no API key:

```sh
git clone https://github.com/zimkk/cabasa && cd cabasa
cargo run --example offline                                  # an agent wants to pay a refund, and stops to ask
cargo run --bin cabasa -- waiting offline.jsonl              # what it wants to do
cargo run --bin cabasa -- approve offline.jsonl 2.1          # you agree
cargo run --example offline                                  # a new process goes on from there
cargo run --bin cabasa -- verify offline.jsonl               # check the whole record
```

## Write an agent

```sh
cargo install --path .
cabasa new hello && cd hello
export ANTHROPIC_API_KEY=...
cargo run
```

```rust
use cabasa::{Agent, Anthropic, Journal, Limits, Policy, Tool};

fn main() -> Result<(), String> {
    let refund = Tool::write("refund", "Pays money back for an order.")
        .text("order", "The order's number")
        .number("dollars", "How much")
        .runs(|input| Ok(format!("refunded {}", input.text("order"))));

    let agent = Agent::new(Anthropic::from_env("claude-opus-5-6")?)
        .instructions("You answer customers of a kettle shop.")
        .tool(refund)
        .policy(Policy::parse(include_str!("policy.json"))?)
        .limits(Limits::new().turns(20).dollars(0.50))
        .build()?;

    let mut run = agent.start(Journal::create("run.jsonl")?)?;
    println!("{:?}", run.say("My kettle, order 1042, came broken.")?);
    Ok(())
}
```

## What is in it

| | |
|---|---|
| **Models** | Claude, any server with the OpenAI chat format (also local ones), or your own `Model`. A backup answers when the first is down |
| **Tools** | Closures with typed fields, checked against a JSON Schema before they run. Tools that only read run in parallel. Ready-made ones for files, for commands and for searching the web |
| **Pictures** | Show an agent PNG, JPEG, GIF or WebP |
| **MCP** | Tools of MCP servers, over HTTP or as programs on your machine, for the protocol of 2026-07-28 and the one before it, with pinning against changed tools |
| **Policies** | Allow, ask or deny by tool and by input, in a [JSON file](docs/policy.md) that a security team can own, with your own rules in code beside it |
| **Approvals** | At once in the terminal, or days later from another process |
| **Limits** | Turns, tool calls, tokens and dollars, checked before the money is spent. Sub-agents draw on their caller's, and many runs can share one budget |
| **Journal** | Every step in one file, hash-chained, with an optional secret key. A run resumes from it after a crash |
| **Long runs** | A conversation that gets too long is replaced by the model's own notes. Stop a run at any moment, and go on later |
| **Sub-agents** | An agent is a tool of another, with its own model, policy and share of the budget |
| **Checked answers** | JSON that fits your schema, and your own checks. A wrong answer goes back to the model with the reason |
| **Traces** | A journal turns into an OpenTelemetry trace, at no cost to the run |
| **Tests** | `Script` stands in for a model, so agents can be tested offline |

There are no dependencies but OpenSSL, no code generation and no runtime. The command line tool is one file of about 530 KB.

## How fast it is

| | Cabasa, journal on disk | Python SDK, no framework | LangGraph, checkpoints in memory |
|---|---|---|---|
| Start, and one question with a tool call | 4 ms | 1,230 ms | 1,771 ms |
| Overhead per turn, over 100 turns | 0.11 ms | 2.87 ms | 8.24 ms |
| 200 runs at once, 1.2 s at best | 1.27 s | 4.00 s | 8.16 s |
| Peak memory of those | 22 MB | 110 MB | 184 MB |

These measure the framework, not the model, and Cabasa was built with the Rust compiler. With a real model most of the time goes to waiting for it. [docs/benchmarks.md](docs/benchmarks.md) has the method and its limits.

## Read on

- [Guide](docs/guide.md): tools, runs, approvals, sub-agents, MCP, testing
- [Policies](docs/policy.md): the file format
- [Safety](docs/safety.md): what is proved, what is tested, what is trusted
- [Architecture](docs/architecture.md): how the parts fit, and the journal's format
- [Cabasa and Rattle](docs/rattle.md): building and proving it with Rattle, and related projects
- [Benchmarks](docs/benchmarks.md)
- [Changes](CHANGELOG.md), and how to [contribute](CONTRIBUTING.md) or [report a security problem](SECURITY.md)
- [Roadmap](docs/roadmap.md)

`./test.sh` runs all checks.

## License

Apache 2.0.
