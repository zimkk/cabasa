# Guide

## Tools

Say what a tool can change by how you start it. The effect decides what happens when no rule of the policy fits.

| Start | Meaning | By default | After a crash inside it |
|---|---|---|---|
| `Tool::read` | Changes nothing | Runs, beside other reads | Runs again |
| `Tool::write` | Changes something | Asks a person | Asks a person |
| `Tool::destructive` | Changes something that is hard to undo | Asks a person | Asks a person |

```rust
let search = Tool::read("search_orders", "Finds orders. Call it before you answer anything about an order.")
    .text("customer", "The customer's email")
    .choice("state", "Which orders", &["open", "closed", "all"])
    .integer("limit", "How many at most")
    .optional("limit")
    .runs(move |input| database.search(input.text("customer"), input.count("limit")));
```

- The function gets input that fits the schema. It returns `Ok` with text, or `Err` with a reason that the model can act on.
- `.field(name, schema, is_required)` takes any JSON Schema for one field, and `.schema(...)` for all of the input. [`schema.rs`](../src/schema.rs) lists the keywords that are checked. Others are ignored.
- `.repeatable()` says that doing it twice is the same as once. Then a run that crashed inside it repeats it without asking. Use it for calls with an idempotency key.
- The model sees at most 100,000 bytes of a result, unless you set `max_tool_output`.

`cabasa::files::tools(folder)` gives `list_files`, `read_file` and `write_file` for one folder.

## Runs

`agent.run(text)` does one task and keeps nothing. For more, start a run with a journal:

```rust
let mut run = agent.start(Journal::create("run.jsonl")?)?;
let outcome = run.say("Summarize the open orders.")?;
let outcome = run.say("Now only those from Bern.")?;    // it knows what came before
```

An `Outcome` has the text, the JSON if you asked for it, what the run used, and one of these:

- `Status::Done`.
- `Status::Paused(calls)`: these calls wait for a person.
- `Status::Stopped(why)`: a limit has no room for another turn, someone stopped it, the model declined, or the provider failed for good.

`run.say` gives an `Err` only when the run itself can't go on, as when the disk is full.

To go on later, also in another process or after a crash, open the journal and resume:

```rust
let outcome = agent.start(Journal::open("run.jsonl")?)?.resume()?;
```

`Journal::at` opens the file if there is one, and else starts it.

Build the agent as before. The journal has the conversation and all decisions, but not your tools, policy or limits. The limits stay those that the run began with. The policy is the present one: calls that were allowed but hadn't started are checked again.

### Stop a run

```rust
let stopper = run.stopper();           // give this to another thread, as for a button
stopper.stop();
```

This cuts the model's answer off, also in a sub-agent. A tool that has started ends first, and no other starts. The outcome is `Stopped`, and `run.resume()` goes on. To say something else instead, first drop what is still open with `run.reject_all("dana", "Never mind.")`.

An answer that is cut off counts with all that was held for it, since nobody knows what it cost.

### Long conversations

Once a conversation has 150,000 tokens, the model writes notes that replace it: what you asked for, what was done, and what is left. This is one more turn, and it comes out of the same limits. Your last message stays word for word, and the journal keeps everything. Policy, limits and approvals aren't part of the conversation, so notes can't change them.

`.shorten_at(tokens)` sets another length, and `u64::MAX` turns it off. For a small model set about half of what it can read.

## Approvals

Without an `approver`, a run that needs a person pauses. Someone answers with the command line, or your own page does it with `cabasa::review`:

```sh
cabasa waiting run.jsonl
cabasa approve run.jsonl 2.1
cabasa reject run.jsonl 2.2 "Ask the customer for a photo first."
```

The model is told why a call was refused. To ask at once instead:

```rust
.approver(|call| {
    if confirm(call) { Answer::Approve("dana".to_string()) } else { Answer::Later }
})
```

A sub-agent without an approver uses its caller's. If nobody can answer, it stops and tells its caller so.

A call that a crash cut off waits too. To approve it runs it again, and to reject it doesn't. If you know what happened, say so in the reason.

## Limits

```rust
Limits::new().turns(30).tool_calls(100).tokens(500_000).dollars(2.50).seconds(900)
```

The defaults are 50 turns, 200 tool calls, 2,000,000 tokens, an hour, and no limit on money.

Before each request, Cabasa sets aside the most that it can use: an estimate of what the model reads, and the longest answer. If that doesn't fit, the answer is made shorter, and if even 256 tokens don't fit, the run stops. After the answer, what wasn't used is free again.

A limit on money needs the model's price. Cabasa knows those of current Claude models at list price. For others set `.price(...)`.

The provider counts tokens after the fact, so the estimate can be too low. Then the last answer can pass the limit by that difference. The excess is counted, and nothing starts after it. An answer that breaks off counts in full, since nobody knows what it cost. So does one from a server that doesn't say how many tokens it used.

## Sub-agents

```rust
let reader = Agent::new(cheap_model).name("reader").tools(reading_tools).build()?;
let lead = Agent::new(strong_model)
    .tool(Tool::agent("reader", "Reads files and gives facts.", reader, Limits::new().turns(20).dollars(0.20)))
    .limits(Limits::new().turns(40).dollars(1.50))
    .build()?;
```

The share is held from the lead's own limits before the sub-agent starts, and what is left comes back. So no tree of agents can use more than its root was given. Set a limit on tokens too, since the default share is as large as the default limit. Several sub-agents that one turn calls work in parallel.

Each has a journal of its own beside the caller's, such as `run.3.1-1.jsonl` for call 3.1. The caller's journal has its last hash.

## MCP

```rust
let tools = Mcp::new("https://mcp.example.com/mcp")
    .header("Authorization", &format!("Bearer {}", token))
    .prefix("tracker")
    .only(&["search", "create_issue"])
    .reads(&["search"])
    .pinned("6c1f...")
    .tools()?;
```

Or a program on this machine:

```rust
let tools = Mcp::program("npx", &["-y", "@modelcontextprotocol/server-filesystem", "drafts"])
    .variable("TOKEN", &token)
    .tools()?;
```

It starts with the first request and ends with the last of its tools. It gets `PATH`, `HOME` and a few more of your variables, but not the rest, which could hold your keys. Behind a proxy, `npx` and the like also need `HTTPS_PROXY` or `NODE_EXTRA_CA_CERTS`, so pass those with `variable`. What it writes to its standard error goes to yours. The policy decides on its calls, but the program itself can do whatever you can, so run only what you trust.

Every tool counts as one that writes unless `reads` names it, since a server's own word on that can't be trusted. `pinned` refuses the server's tools if a name, description or schema has changed since you looked. To get the value, pin to `"0"` and read the error.

Cabasa doesn't do the OAuth login itself, so pass a token. In a Rattle build only servers over HTTP work, since Rattle can't start programs.

## Models

```rust
Anthropic::from_env("claude-opus-5-6")?.effort("high")
OpenAi::new("http://localhost:11434/v1", "qwen3", "")          // any server with the chat completions format
```

- For Claude, prompt caching is on. So is the beta that lets another Claude model answer where the first declines, which `.fallbacks(false)` turns off. Then such a turn costs what that model costs, while Cabasa counts the price of the one that you named.
- Claude Opus 5.6 needs 30 days of data retention at Anthropic. Organizations with zero retention can use `claude-opus-5-5`.
- The longest answer is 64,000 tokens. Many local servers refuse that, so set `.max_tokens(4_000)` on the agent, and `.shorten_at(...)` too.
- OpenAI's own servers want `.limit_field("max_completion_tokens")`.
- For another provider, implement [`Model`](../src/model.rs), which has three methods.

`HTTPS_PROXY`, `NO_PROXY`, `SSL_CERT_FILE` and `SSL_CERT_DIR` work as usual. To trust only your own authority, set both of the last two, since each replaces just one of the places where OpenSSL looks.

## Watch a run

`.on_event(|agent, event| ...)` gets the text as it comes, and each decision, call, result, retry and cost. Forward them to your logs or metrics.

## Test an agent

```rust
let model = Script::new()
    .calls(&[("a", "refund", r#"{"order":"1042","dollars":900}"#)])
    .says("I can't refund that much.");
let outcome = agent_with(model).run("Refund me")?;
assert!(outcome.is_done());
```

The real tools, policy, limits and journal run, and only the model is a script. With `Agent::with(Arc::new(script))` you keep a handle, and `script.seen()` gives what the model was sent.

## In production

- **Many runs:** an `Agent` is shared by any number of threads, and each run has its own journal. One thread per run is fine for thousands of runs.
- **Several machines:** put the journal on a disk that whoever resumes can reach. A lock lets only one process have it open. Network file systems without working locks aren't safe for this.
- **Secrets:** the journal holds everything that the model and the tools said. Protect and delete it like the data in it.
- **Tools that hang or panic:** Cabasa has no time limit for a tool, so give yours one. A panic in a tool ends the run like a crash, and the journal shows the call as cut off. Return `Err` instead.
- **Untrusted text:** a web page or an email can talk a model into anything. Assume so, and let the policy limit what the tools can do. That is what it is for.
