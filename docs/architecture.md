# Architecture

```
                     your code
                         |
   policy  ----------> agent <---------- tools: closures, files, MCP, other agents
                         |
      model <--------- state ---------> journal
   (Claude, OpenAI,      |              (one line a step,
    your own)          kernel            hash-chained)
                 limits and stages
```

| Part | What it does |
|---|---|
| [`kernel/`](../kernel/src/lib.rt) | Decides whether an amount may be held and whether a step may be taken. No IO, no allocation |
| [`state.rs`](../src/state.rs) | Computes a run's state from its records. The only caller of the kernel's steps |
| [`agent.rs`](../src/agent.rs) | The loop: ask the model, decide on calls, run them, answer |
| [`journal.rs`](../src/journal.rs) | Writes, checks and locks the record |
| [`policy.rs`](../src/policy.rs), [`schema.rs`](../src/schema.rs) | Judge a call |
| [`models/`](../src/models) | Translate for each provider |
| [`budget.rs`](../src/budget.rs) | One ledger of the kernel for many runs, in memory or in a file |
| [`trace.rs`](../src/trace.rs) | Turns a journal into an OpenTelemetry trace |
| [`mcp.rs`](../src/mcp.rs), [`process.rs`](../src/process.rs), [`oauth.rs`](../src/oauth.rs) | Tools of MCP servers, those of them that are programs, and signing in |
| [`review.rs`](../src/review.rs) | Lists runs, and answers calls that wait, without the agent |
| [`http.rs`](../src/http.rs), [`tls.rs`](../src/tls.rs) | The network. `tls.rs` has the only `unsafe` code |

## A step

1. The loop writes what it is about to do. `state.rs` applies it, and refuses it if the kernel does.
2. The record goes into the journal. Before a tool that can't be repeated starts, it is synced to the disk.
3. The thing happens.
4. The result is written the same way.

A run never does anything that its journal doesn't announce. So after a crash, the journal tells which calls were open, and the run goes on from the last record.

## A call's stages

```
proposed --allow--> cleared --start--> started --finish--> finished
    |                 ^  |                |
    +--ask--> waiting-+  |                +--crash--> unknown --approve, or repeat--> cleared
    |           |        |                               |
    +--deny-----+--------+--reject or deny---------------+--> refused
```

## The journal's format

Each line is an object with `number`, `time` (milliseconds since 1970), `kind`, `data` and `hash`. The hash is SHA-256, or HMAC-SHA-256 with a key, of the previous hash, a line feed, and the text of the line between its first brace and `,"hash"`.

| Kind | When |
|---|---|
| `start` | A run begins, with its limits |
| `user` | Someone gave it something to do |
| `turn`, then `reply` or `fail` | A request to the model. `turn` has what was held, and the others what was used |
| `turn`, then `shorten` or `fail` | A request for notes. `shorten` has them, and they replace the conversation |
| `correct` | The answer didn't pass its checks, and the model was told why |
| `rule` | The policy and your rules decided on a call |
| `approve`, `reject` | A person did, or a limit had no room |
| `begin`, then `finish` | A tool ran |
| `lose`, `repeat` | A crash cut a call off, and it may run again without asking |
| `end` | Control went back to the caller |

## Choices

- **Threads, not async.** A run waits for one thing at a time. Threads keep stack traces and closures simple, cost little memory each, and are what Rattle has.
- **The common part of two languages.** The code avoids what Rattle's Rust dialect lacks, such as procedural macros and most crates.
- **A request is never sent twice.** If a connection breaks, the server may have acted, so the HTTP client reports it. The loop then asks the model again, which is safe, and gives a failed MCP call to the model as an error.
- **JSON with duplicate keys is refused.** Two parsers can read such an object differently, and then a policy would check another value than the tool uses.
