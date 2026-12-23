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

## Tested

- **The code is the model.** [`kernel/src/lib.rt`](../kernel/src/lib.rt) is the core. A test compares its table of steps with the model's text, all 126 cases, and its meters with the model's formulas for all small numbers and at the edges.
- **The code compiles in Rattle.** Rattle's bootstrap compiler turns it into a program that gives the expected results. That compiler ran with `--unproved`, so it checked no contracts.
- **The rest of the framework** has tests for approvals in another process, a process killed inside a tool, changed journals, limits within one turn, broken HTTP, wrong certificates, links that lead out of a folder, and MCP servers made with versions 1 and 2 of the official SDK.

## Not proved

- **The contracts in `lib.rt` haven't been checked.** That needs Rattle's full compiler, which takes hours to build on a large machine. The specifications in `kernel/specs` haven't been through it either, and the proofs are still to be written.
- **The framework around the core is ordinary code.** The loop, the journal, JSON, HTTP and the policy matcher are tested, not proved. What they must get right is to ask the core. Each step goes through one function, [`State::apply`](../src/state.rs), live and on replay, so there is one place to review.
- **OpenSSL, the operating system and your tools** are trusted. A tool that says it only reads and then writes gets past the policy.

## What the journal shows

`cabasa verify` checks each record's hash, and then replays the run through the core. So it finds a changed, missing or swapped record, and also a run that started a tool without a grant.

Two limits. Without a key, whoever can write the file can make a new chain, so give a key with `Journal::create_keyed` if that matters. And whoever cuts records off the end leaves a journal that is right as far as it goes, so keep the last hash elsewhere if that matters.

## Report a problem

There is no public repository yet, so there is no address either. This line changes when there is one.
