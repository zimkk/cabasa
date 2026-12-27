# What is proved, tested and trusted

## Proved

[`model/`](../model/src) states the core's rules in AnTT, the proof language of Rattle, and proves them for every sequence of steps. `model/check.sh` checks it in about two seconds, without a cache, and refuses axioms and holes.

| Theorem | In words |
|---|---|
| `never-past-limit` | What is spent and held is never more than the limit |
| `honest-work-is-exact` | If no work uses more than was held for it, nothing goes over |
| `nothing-is-lost` | All that work used is counted, as spent or as over |
| `over-stops-everything` | Once anything went over, nothing more may start |
| `delegation-is-sound` | A sub-agent that keeps its share keeps its caller's limit |
| `a-denial-wins`, `order-is-irrelevant` | Of several verdicts the strictest counts, in any order |
| `every-start-was-granted` | A call that can't be repeated starts at most as often as it was allowed or approved |
| `denied-never-starts`, `refused-never-starts` | Neither ever starts |
| `finished-never-restarts` | A finished call doesn't start again |
| `waiting-needs-a-person`, `lost-needs-a-person` | Nothing but a person's approval gets such a call to start, unless its tool is repeatable |

To see that the theorems have teeth, we broke the model in six ways, such as a settlement that forgets the excess. The checker refused all six.

## Proved of the code itself

The contracts in [`kernel/src/lib.rt`](../kernel/src/lib.rt) are proved by Rattle's own compiler, for every input and with no axiom of ours. So this is about the code that runs in a Rattle build, not about a model of it.

| Function | Contract |
|---|---|
| `Meter::hold` | Gives exactly what `specs.hold` says, and the result fits the limit |
| `Meter::settle` | Keeps the limit, frees what was held, still fits, counts all that was used, and never forgets that something went over |
| `Ledger::hold`, `Ledger::settle` | All four meters still fit |
| `Verdict::and`, `Stage::next` | Are exactly the tables in [`kernel/specs`](../kernel/specs/Lib.antt), which are those of the model |

Each function is also proved never to panic, never to overflow and always to return. When we broke the code on purpose, as by letting a waiting call start, the compiler refused it.

`bazel build //kernel/demo` makes a program from the core. Rattle gives it a full verdict, which covers its machine code too, and lists no axioms.

## Tested

- **The specifications are the model.** A test compares the code's table of steps with the model's text, all 126 cases, and its meters with the model's formulas for all small numbers and at the edges.
- **The framework runs in Rattle.** Its full compiler takes all of `src/` but the part that starts programs, and 62 of the 63 tests of agents, policies, parsers and the network pass in that build. The other one lets a tool panic, which ends the process there. The tests that start other processes can't run there either, since Rattle can't start one.
- **Real models.** `cargo run --example live` has a Claude model stream, call tools, fit a schema, wait for approval, use a sub-agent, shorten its conversation, stop halfway, correct an answer, look at a picture, read a PDF, mend a program, read from the cache and search the web. Claude Opus 5.6, Sonnet 5.6 and Haiku 5.5 passed on December 27, 2026. The OpenAI format was tried against Anthropic's endpoint for it, with Haiku 5.5, and against Ollama with Qwen 2.5 3B, which called tools, waited for approval and used a sub-agent, but was too slow or too small for the longer checks. It wasn't tried against OpenAI itself. It isn't part of `test.sh`, since it costs money.
- **The rest of the framework** has tests for approvals in another process, a process killed inside a tool, changed journals, limits within one turn, broken HTTP, wrong certificates, links that lead out of a folder, sign-ins to the wrong server, a budget that ten threads share through a file, and MCP servers made with versions 1 and 2 of the official SDK.

## Not proved

- **The framework around the core.** The loop, the journal, JSON, HTTP and the policy matcher are tested, not proved, also in a Rattle build, which skips proofs for them. What they must get right is to ask the core. Each step goes through one function, [`State::apply`](../src/state.rs), live and on replay, so there is one place to review.
- **A build with the Rust compiler** uses the core with its contracts removed. The code is the same, but rustc proves nothing about it.
- **A shared budget** uses the proved ledger, but the lock around it, its file and the waiting are only tested. Whoever can write the file can change the budget.
- **Signing in** to MCP servers is tested against a small server of our own, by the protocol's text, and not yet against a well-known service.
- **Searches by the provider** never reach the policy, since Anthropic does them. Leave `web_search` off where that matters.
- **A program that `run_command` starts** can do whatever you can. The policy sees its name and arguments, and nothing after that.
- **OpenSSL, the operating system and your tools** are trusted. A tool that says it only reads and then writes gets past the policy.
- **Rattle itself** is a research preview. We used a compiler that we built from its source, and trust it and its proof checker.

## What the journal shows

`cabasa verify` checks each record's hash, and then replays the run through the core. So it finds a changed, missing or swapped record, and also a run that started a tool without a grant.

Two limits. Without a key, whoever can write the file can make a new chain, so give a key with `Journal::create_keyed` if that matters. And whoever cuts records off the end leaves a journal that is right as far as it goes, so keep the last hash elsewhere if that matters.

## Report a problem

[SECURITY.md](../SECURITY.md) says how, in private.
