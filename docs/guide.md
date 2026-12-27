# Guide

- **Start:** [tools](#tools), [runs](#runs), [approvals](#approvals), [limits](#limits), [tests](#test-an-agent)
- **Go further:** [rules in code](#rules-in-code), [checked answers](#answers), [sub-agents](#sub-agents), [MCP](#mcp), [models](#models), [fixed workflows](#fixed-workflows)
- **Run it for real:** [watch a run](#watch-a-run), [in production](#in-production)

A run is a conversation with a goal. The agent asks the model, the policy decides on each tool call that comes back, the tools run, and their results go to the model, until it is done, needs a person or reaches a limit. Every step is written to the run's journal first, and a run is nothing but its journal. That is why it can stop and go on anywhere.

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
- In the function, `input.text("order")`, `.integer(..)`, `.number(..)`, `.count(..)` and `.is(..)` give a field, or an empty value if an optional one is missing. `.at("address.city")` goes deeper.
- `.repeatable()` says that doing it twice is the same as once. Then a run that crashed inside it repeats it without asking. Use it for calls with an idempotency key.
- `.seconds(30)` is how long the model waits for the tool. Then it is told so, and the run goes on. Nothing can end your code from outside, so it goes on too, and may still take effect.
- The model sees at most 100,000 bytes of a result, unless you set `max_tool_output`.

### Ready-made tools

- `files::tools(folder)?` gives `list_files`, `find_text`, `read_file`, `edit_file` and `write_file` for one folder. `files::reading(folder)?` gives only the first three, which change nothing.
- `commands::tool(folder, &["cargo", "git"], 60)?` gives `run_command`, which starts one of these programs with a list of arguments. There is no shell, the program gets none of your secrets from the environment, and it ends after 60 seconds. It asks a person each time. To allow some calls, name the program and its first arguments in the policy, as in `"when": { "program": { "equals": "cargo" }, "args.0": { "one_of": ["check", "test"] } }`. A program can do whatever you can, also outside the folder, so put an agent that works alone into a container. A Rattle build doesn't have this tool.
- `Anthropic::from_env(...)?.web_search(3)` lets Claude search the web up to three times a request. Anthropic does the searches, for a cent each, so no policy sees them. What they find counts as input, so Cabasa sets 25,000 tokens aside for each search, and a tight limit leaves no room for one.

## Rules in code

```rust
.rule(|call| {
    if call.tool == "refund" && is_holiday() { Some(Decision::ask("The shop is closed today.")) } else { None }
})
```

For what a policy file can't say. The strictest of the rules and the policy wins, so a rule can hold a call back but never let one through that the policy doesn't. It runs again when a paused run goes on.

## Answers

```rust
Agent::new(model)
    .output(schema)                                     // the answer has to be JSON that fits
    .check(|text| if text.contains("kettle") { Ok(()) } else { Err("Name the product.".to_string()) })
```

An answer that fails goes back to the model with the reason, twice at most, and then the run stops with that reason. `.corrections(count)` sets another number. Each try is a turn, so it comes out of the limits.

## Runs

`agent.run(text)` does one task and keeps nothing. For more, start a run with a journal:

```rust
let mut run = agent.start(Journal::create("run.jsonl")?)?;
let outcome = run.say("Summarize the open orders.")?;
let outcome = run.say("Now only those from Bern.")?;    // it knows what came before
```

To show pictures or PDF documents too: `run.show("What is broken here?", &[Attachment::read("kettle.jpg")?])`. They stay in the journal. Not every server with the OpenAI format takes documents.

An `Outcome` has the text, the JSON if you asked for it, what the run used, and one of these:

- `Status::Done`.
- `Status::Paused(calls)`: these calls wait for a person.
- `Status::Stopped(why)`: a limit has no room for another turn, someone stopped it, the model declined, or the provider failed for good.

`run.say` gives an `Err` only when the run itself can't go on, as when the disk is full.

To go on later, also in another process or after a crash, open the journal and resume:

```rust
let outcome = agent.start(Journal::open("run.jsonl")?)?.resume()?;
```

`Journal::at` opens the file if there is one, and else starts it. Then `run.is_open()` says whether there is something to resume. [`desk.rs`](../examples/desk.rs) is built on these two, so it can be killed and started at any time.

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

For an agent in a terminal, `terminal::approve` asks there and `terminal::show` prints the answer as it comes: `.approver(terminal::approve).on_event(terminal::show)`.

With many runs in one folder, `cabasa waiting runs` lists all calls that wait, and `cabasa runs runs` each run with its state and its cost. `cabasa::review::runs` gives the same in code, for a page of your own.

A call that a crash cut off waits too. To approve it runs it again, and to reject it doesn't. If you know what happened, say so in the reason.

## Limits

```rust
Limits::new().turns(30).tool_calls(100).tokens(500_000).dollars(2.50).seconds(900)
```

The defaults are 50 turns, 200 tool calls, 2,000,000 tokens, an hour, and no limit on money.

Before each request, Cabasa sets aside the most that it can use: an estimate of what the model reads, and the longest answer. If that would be more than half of the money left, the answer's room is made smaller, though not below 8,000 tokens while there is money for those. If even 256 tokens don't fit, the run stops. After the answer, what wasn't used is free again.

If the process dies during a request, all that was set aside counts as used, since nobody knows what it cost. So give a run that has to outlive crashes several times what it usually needs.

A limit on money needs the model's price. Cabasa knows those of current Claude models at list price. For others set `.price(...)`.

The provider counts tokens after the fact, so the estimate can be too low. Then the last answer can pass the limit by that difference. The excess is counted, and nothing starts after it. An answer that breaks off counts in full, since nobody knows what it cost. So does one from a server that doesn't say how many tokens it used.

### One budget for many runs

```rust
let today = Budget::file("budget-2026-12-27.json").dollars(25.0);
let agent = Agent::new(model).budget(&today).build()?;       // and others, with the same budget
println!("${:.2}", today.used()?.cost as f64 / 1e6);
```

Each run keeps its own limits, and all of them together keep the budget, by the same proved core. While others hold what a run needs, it waits. Once the budget is used up, runs stop, and go on with `resume` under a new one. A budget can limit `dollars`, `tokens` and `turns`, and what you don't set has no limit.

`Budget::file` keeps the count in a file, for all processes and machines that use the same one, also after a restart. The disk needs working locks, as for journals. If a process dies during a request, its share is free for nobody, and counts as used after five minutes. `Budget::new()` lives in one process and needs no file.

## Sub-agents

```rust
let reader = Agent::new(cheap_model).name("reader").tools(reading_tools).build()?;
let lead = Agent::new(strong_model)
    .tool(Tool::agent("reader", "Reads files and gives facts.", reader, Limits::new().turns(20).dollars(0.20)))
    .limits(Limits::new().turns(40).dollars(1.50))
    .build()?;
```

The share is held from the lead's own limits before the sub-agent starts, and what is left comes back. So no tree of agents can use more than its root was given. A sub-agent whose share is larger than what is left gets half of that, so its caller can still go on. Several sub-agents that one turn calls work in parallel.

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

### Sign in

| Who signs in | How |
|---|---|
| A person | `cabasa login https://mcp.example.com/mcp` once, and `.signed_in()` in the agent. It opens the server's own page, and renews the sign-in when it ends |
| The program itself | `.machine(issuer, client_id, secret, scope)`, for a server that takes client credentials |
| Something of yours | `.token(function)`, which is asked for each request, as for a store of secrets |

This follows the protocol's rules for OAuth 2.1. The secret goes only to the issuer that you name, and tokens go only to their server, over HTTPS. A sign-in is kept in `~/.cabasa`, or in `CABASA_HOME`, in a file that only you can read. Windows has no such mode for a file, so there it is as safe as your profile's folder. If a server wants its clients registered beforehand, give the id: `cabasa login <url> <client id>`.

In a Rattle build only servers over HTTP work, since Rattle can't start programs.

## Models

```rust
Anthropic::from_env("claude-opus-5-6")?.effort("high")
OpenAi::new("http://localhost:11434/v1", "qwen3", "")          // any server with the chat completions format
```

- For Claude, prompt caching is on: the tools and instructions are shared by all runs of an agent, and each run reads its own conversation from the cache. To profit, keep what changes, such as today's date, out of the instructions, and say it in the first message. `.cache_for_an_hour()` pays off where people often take longer than five minutes to answer.
- `.fast()` gives answers faster for twice the price, with models that have it, such as `claude-opus-5-5`. `.effort("low")` makes answers both faster and cheaper, and is worth a try first.
- Also on is the beta that lets another Claude model answer where the first declines, which `.fallbacks(false)` turns off. Then such a turn costs what that model costs, while Cabasa counts the price of the one that you named.
- Claude Opus 5.6 needs 30 days of data retention at Anthropic. Organizations with zero retention can use `claude-opus-5-5`.
- The longest answer is 64,000 tokens. Many local servers refuse that, so set `.max_tokens(4_000)` on the agent, and `.shorten_at(...)` too.
- `Backup::new(first).then(second)` asks the second model when the first fails, and passes the first over for a minute. A limit on money counts the dearer price of the two.
- OpenAI's own servers want `.limit_field("max_completion_tokens")`.
- For another provider, implement [`Model`](../src/model.rs), which needs three methods.

`HTTPS_PROXY`, `NO_PROXY`, `SSL_CERT_FILE` and `SSL_CERT_DIR` work as usual. To trust only your own authority, set both of the last two, since each replaces just one of the places where OpenSSL looks.

## Watch a run

`.on_event(|agent, event| ...)` gets the text as it comes, and each decision, call, result, retry and cost. Forward them to your logs or metrics.

For OpenTelemetry, turn the journal into a trace, after the run or during it:

```sh
cabasa trace run.jsonl http://localhost:4318      # without a URL it prints the trace
```

It has a span for each request, tool call, sub-agent and wait for a person, with times, tokens and cost, by the [conventions for generative AI](https://github.com/open-telemetry/semantic-conventions-genai). It has nothing that the user, the model or the tools said. In code, `cabasa::trace::otlp` gives the same as JSON.

## Test an agent

```rust
let model = Script::new()
    .calls(&[("a", "refund", r#"{"order":"1042","dollars":900}"#)])
    .says("I can't refund that much.");
let outcome = agent_with(model).run("Refund me")?;
assert!(outcome.is_done());
```

The real tools, policy, limits and journal run, and only the model is a script. A script costs nothing unless you give it a `.price(...)`. With `Agent::with(Arc::new(script))` you keep a handle, and `script.seen()` gives what the model was sent.

When a real run went wrong, make it a test:

```rust
let model = Script::from_journal("runs/ticket-1042.jsonl", "")?;    // the same answers, with no model
let outcome = agent_with(model).run("My kettle, order 1042, came broken.")?;
assert!(matches!(outcome.status, Status::Paused(_)));                // now the new policy holds it back
```

The tools do run again, so give the agent ones that are safe in a test.

To compare models or instructions, run the same cases through each and count. That is an ordinary loop:

```rust
for (question, expected) in cases {
    let outcome = agent.run(question)?;
    println!("{} {} ${:.4}", outcome.text.contains(expected), question, outcome.used.cost as f64 / 1e6);
}
```

## Fixed workflows

When you know the steps, write them in Rust and use an agent for each one that needs a model. A chain is one `run` after another, a choice is a `match` on `outcome.json`, and steps side by side are threads:

```rust
let reviews = std::thread::scope(|scope| {
    let threads: Vec<_> = files.iter().map(|file| scope.spawn(|| reviewer.run(file))).collect();
    threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Vec<_>>()
});
```

There is no graph to learn, and the compiler checks the steps. From async code, call a run with your runtime's way to run blocking code, such as `tokio::task::spawn_blocking`.

## In production

- **Many runs:** an `Agent` is shared by any number of threads, and each run has its own journal. One thread per run is fine for thousands of runs.
- **Several machines:** put the journal on a disk that whoever resumes can reach. A lock lets only one process have it open. Network file systems without working locks aren't safe for this.
- **Secrets:** the journal holds everything that the model and the tools said. Protect and delete it like the data in it.
- **Tools that hang or panic:** give tools that wait for others `.seconds(...)`. A panic in one with that limit is an error for the model. In others, and always in a Rattle build, it ends the run like a crash, and the journal shows the call as cut off. Return `Err` instead.
- **Untrusted text:** a web page or an email can talk a model into anything. Assume so, and let the policy limit what the tools can do. That is what it is for.
