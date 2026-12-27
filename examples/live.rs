//! Tries every part of Cabasa that a real model has to agree with. It costs a few cents, and about $1 at the very most.
//!
//! `ANTHROPIC_API_KEY=... cargo run --example live [model]`, or for a server with the OpenAI format:
//! `OPENAI_BASE_URL=https://api.openai.com/v1 OPENAI_API_KEY=... cargo run --example live <model>`
//!
//! The output holds no secrets, so it can go into a bug report.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cabasa::json::Json;
use cabasa::model::{Model, Price};
use cabasa::{Agent, Anthropic, Attachment, Event, Journal, Limits, OpenAi, Policy, Status, Tool};

type Check = fn(Arc<dyn Model>) -> Result<Costs, String>;

/// Millionths of a dollar, and tokens.
type Costs = (u64, u64);

fn limits() -> Limits {
    Limits::new().turns(8).tokens(200_000).dollars(0.15).seconds(180)
}

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or(String::new())
}

fn model(name: Option<String>) -> Result<Arc<dyn Model>, String> {
    let url = setting("OPENAI_BASE_URL");
    if url.is_empty() {
        let made = Anthropic::from_env(&name.unwrap_or("claude-opus-5-6".to_string()))?;
        return Ok(Arc::new(made));
    }
    let name = name.ok_or("name the model".to_string())?;
    let made = OpenAi::new(&url, &name, &setting("OPENAI_API_KEY")).price(Price {
        // Cabasa doesn't know the price, so this assumes a dear one, for the limit on cost.
        input: 5_000_000,
        output: 25_000_000,
        cache_read: 5_000_000,
        cache_write: 5_000_000,
    });
    // OpenAI's own servers want the newer field, and most others the older one.
    let is_new = url.contains("api.openai.com");
    Ok(Arc::new(made.limit_field(if is_new { "max_completion_tokens" } else { "max_tokens" })))
}

fn agent(model: Arc<dyn Model>) -> cabasa::agent::Builder {
    Agent::with(model).max_tokens(2_000).limits(limits())
}

fn expect(is_so: bool, what: &str, outcome: &cabasa::Outcome) -> Result<Costs, String> {
    if is_so { Ok((outcome.used.cost, outcome.used.tokens)) } else { Err(format!("{}; {:?}", what, outcome)) }
}

fn text(model: Arc<dyn Model>) -> Result<Costs, String> {
    let pieces = Arc::new(AtomicU64::new(0));
    let inner = pieces.clone();
    let agent = agent(model)
        .on_event(move |_, event| {
            if let Event::Text(_) = event {
                inner.fetch_add(1, Ordering::SeqCst);
            }
        })
        .build()?;
    let outcome = agent.run("Answer with the word kettle and nothing else.")?;
    let is_right = outcome.is_done() && outcome.text.to_lowercase().contains("kettle");
    expect(is_right && pieces.load(Ordering::SeqCst) > 0 && outcome.used.tokens > 0, "no streamed answer", &outcome)
}

fn tools(model: Arc<dyn Model>) -> Result<Costs, String> {
    let calls = Arc::new(AtomicU64::new(0));
    let inner = calls.clone();
    let stock = Tool::read("stock", "Says how many pieces of one item are in stock.")
        .choice("item", "The item", &["kettle", "teapot"])
        .runs(move |input| {
            inner.fetch_add(1, Ordering::SeqCst);
            Ok(if input.text("item") == "kettle" { "417" } else { "386" }.to_string())
        });
    let agent = agent(model).tool(stock).build()?;
    let outcome = agent.run("How many kettles and how many teapots are in stock? Look up both.")?;
    let is_right = outcome.text.contains("417") && outcome.text.contains("386");
    expect(outcome.is_done() && is_right && calls.load(Ordering::SeqCst) >= 2, "the tools weren't used", &outcome)
}

fn output(model: Arc<dyn Model>) -> Result<Costs, String> {
    let schema = r#"{"type":"object","additionalProperties":false,"required":["city","country"],
        "properties":{"city":{"type":"string"},"country":{"type":"string"}}}"#;
    let agent = agent(model).output(Json::parse(schema).map_err(|error| error.to_string())?).build()?;
    let outcome = agent.run("Where does the Eiffel Tower stand?")?;
    let city = outcome.json.as_ref().map(|json| json.text("city")).unwrap_or("");
    expect(outcome.is_done() && city == "Paris", "no JSON that fits", &outcome)
}

fn approval(model: Arc<dyn Model>) -> Result<Costs, String> {
    let path = std::env::temp_dir().join(format!("cabasa-live-{}.jsonl", std::process::id()));
    let path = path.to_string_lossy().to_string();
    let _ = std::fs::remove_file(&path);
    let refund = Tool::write("refund", "Pays an order's price back. The shop's staff approves it on its own.")
        .text("order", "The order's number")
        .runs(|_| Ok("paid, with the receipt number 7731".to_string()));
    let agent = agent(model).tool(refund).build()?;
    let outcome = agent.start(Journal::create(&path)?)?.say("Refund order 1042, and tell me the receipt number.")?;
    let call = match &outcome.status {
        Status::Paused(calls) if calls.len() == 1 => calls[0].key.clone(),
        _ => return Err(format!("it didn't wait for a person; {:?}", outcome)),
    };
    cabasa::review::approve(&path, "", &call, "the live test")?;
    let outcome = agent.start(Journal::open(&path)?)?.resume()?;
    let _ = std::fs::remove_file(&path);
    expect(outcome.is_done() && outcome.text.contains("7731"), "it didn't go on after the approval", &outcome)
}

fn helper(model: Arc<dyn Model>) -> Result<Costs, String> {
    let shelf = Tool::read("shelf", "Says on which shelf an item is.")
        .text("item", "The item")
        .runs(|_| Ok("shelf 6203".to_string()));
    let clerk = agent(model.clone()).name("clerk").tool(shelf).build()?;
    let share = Limits::new().turns(4).tokens(50_000).dollars(0.07);
    let lead = agent(model).tool(Tool::agent("clerk", "Knows the warehouse. Give it one question.", clerk, share));
    let outcome = lead.build()?.run("Ask the clerk on which shelf the kettles are, and tell me.")?;
    let is_right = outcome.is_done() && outcome.text.contains("6203") && outcome.used.turns >= 4;
    expect(is_right, "the sub-agent wasn't used", &outcome)
}

fn shorten(model: Arc<dyn Model>) -> Result<Costs, String> {
    let count = Arc::new(AtomicU64::new(0));
    let inner = count.clone();
    let page =
        Tool::read("page", "Gives a page of the shop's manual.").integer("number", "The page, from 1").runs(|input| {
            Ok(format!("Page {}. {}", input.count("number"), "Rinse the kettle with water. ".repeat(150)))
                .map(|text| if input.count("number") == 2 { format!("{} The code is 5519.", text) } else { text })
        });
    let agent = agent(model)
        .tool(page)
        .shorten_at(2_500)
        .policy(Policy::new().max_calls("page", 6))
        .on_event(move |_, event| {
            if let Event::Shortened { .. } = event {
                inner.fetch_add(1, Ordering::SeqCst);
            }
        })
        .build()?;
    let outcome = agent.run("Read pages 1, 2 and 3 of the manual, one after the other. Which code does it name?")?;
    let is_right = outcome.is_done() && outcome.text.contains("5519");
    expect(is_right && count.load(Ordering::SeqCst) > 0, "the notes lost the thread", &outcome)
}

fn correct(model: Arc<dyn Model>) -> Result<Costs, String> {
    let agent = agent(model)
        .check(
            |text| if text.contains("BLUE") { Ok(()) } else { Err("Write the color in capital letters.".to_string()) },
        )
        .build()?;
    let outcome = agent.run("Which color is a clear sky at noon? Answer with one word.")?;
    expect(outcome.is_done() && outcome.used.turns >= 2, "the check didn't correct it", &outcome)
}

fn picture(model: Arc<dyn Model>) -> Result<Costs, String> {
    let flag = Attachment::new(include_bytes!("flag.png"))?;
    let agent = agent(model).build()?;
    let mut run = agent.start(Journal::in_memory())?;
    let outcome = run.show("Which color is the top half, and which the bottom half?", &[flag])?;
    let text = outcome.text.to_lowercase();
    expect(outcome.is_done() && text.contains("red") && text.contains("blue"), "it didn't see the picture", &outcome)
}

/// A document of one page with one line of text.
fn page() -> String {
    let words = "BT /F1 24 Tf 40 100 Td (The code of this kettle is 9047.) Tj ET";
    let parts = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 200] /Contents 4 0 R \
         /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_string(),
        format!("<< /Length {} >>\nstream\n{}\nendstream", words.len(), words),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut file = "%PDF-1.4\n".to_string();
    let mut places = "0000000000 65535 f \n".to_string();
    for (i, part) in parts.iter().enumerate() {
        places.push_str(&format!("{:010} 00000 n \n", file.len()));
        file.push_str(&format!("{} 0 obj\n{}\nendobj\n", i + 1, part));
    }
    let start = file.len();
    format!("{}xref\n0 6\n{}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n", file, places, start)
}

fn document(model: Arc<dyn Model>) -> Result<Costs, String> {
    let agent = agent(model).build()?;
    let mut run = agent.start(Journal::in_memory())?;
    let outcome = run.show("Which code does this document name?", &[Attachment::new(page().as_bytes())?])?;
    expect(outcome.is_done() && outcome.text.contains("9047"), "it didn't read the document", &outcome)
}

fn cache(model: Arc<dyn Model>) -> Result<Costs, String> {
    let read = Arc::new(AtomicU64::new(0));
    let inner = read.clone();
    let date = Tool::read("date", "Says today's date.").runs(|_| Ok("March 3".to_string()));
    let agent = agent(model)
        .instructions(&"Every kettle has a lid, a spout and a handle, and is sold with a guarantee. ".repeat(400))
        .tool(date)
        .on_event(move |_, event| {
            if let Event::Replied { usage, .. } = event {
                inner.fetch_add(usage.cache_read, Ordering::SeqCst);
            }
        })
        .build()?;
    let outcome = agent.run("Look up today's date, and tell me.")?;
    let is_right = outcome.is_done() && read.swap(0, Ordering::SeqCst) > 1_000;
    let first = expect(is_right, "the second request read nothing from the cache", &outcome)?;
    // Another run has the same instructions, and says something else from there on.
    let outcome = agent.run("What does every kettle have? Answer in one line.")?;
    let is_right = outcome.is_done() && read.load(Ordering::SeqCst) > 1_000;
    let second = expect(is_right, "another run read nothing from the cache", &outcome)?;
    Ok((first.0 + second.0, first.1 + second.1))
}

/// The faster and dearer mode, and the cache that lasts longer, which only some models have.
fn fast(name: &str) -> Result<Costs, String> {
    let model = Anthropic::from_env(name)?.fast().cache_for_an_hour();
    let agent = Agent::new(model).max_tokens(1_000).limits(limits()).build()?;
    let outcome = agent.run("Answer with the word kettle and nothing else.")?;
    expect(outcome.is_done() && outcome.text.to_lowercase().contains("kettle"), "no answer", &outcome)
}

/// Finds a mistake in a small program, mends it, and runs its test, with a policy that allows only that.
fn mend(model: Arc<dyn Model>) -> Result<Costs, String> {
    let folder = std::env::temp_dir().join(format!("cabasa-live-{}", std::process::id()));
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).map_err(|error| error.to_string());
    write("total.sh", "# Prints the price of $1 kettles at $2 dollars each.\necho $(($1 + $2))\n")?;
    write("test.sh", "[ \"$(sh total.sh 3 7)\" = 21 ] && echo passed || { echo failed; exit 1; }\n")?;
    let policy = r#"{"rules":[
        {"tools":"edit_file","when":{"path":{"equals":"total.sh"}},"then":"allow"},
        {"tools":"run_command","when":{"args.0":{"equals":"test.sh"}},"then":"allow"}]}"#;
    let path = folder.to_string_lossy().to_string();
    let agent = agent(model)
        .tools(cabasa::files::tools(&path)?)
        .tool(cabasa::commands::tool(&path, &["sh"], 10)?)
        .policy(Policy::parse(policy)?)
        .build()?;
    let outcome =
        agent.run("`sh test.sh` fails. Mend total.sh with edit_file, and run the test again until it passes.");
    let mended = std::fs::read_to_string(folder.join("total.sh")).unwrap_or(String::new());
    let _ = std::fs::remove_dir_all(&folder);
    let outcome = outcome?;
    expect(outcome.is_done() && mended.contains('*'), "the program is still wrong", &outcome)
}

fn search(name: &str) -> Result<Costs, String> {
    // What a search finds is held at its most, so this needs more room than the others.
    let agent = Agent::new(Anthropic::from_env(name)?.web_search(1))
        .max_tokens(2_000)
        .limits(limits().dollars(0.40))
        .build()?;
    let mut run = agent.start(Journal::in_memory())?;
    let outcome = run.say("Search the web for the newest stable version of Rust, and name it.")?;
    if !outcome.is_done() || !outcome.text.contains("1.") {
        return expect(false, "no answer from the web", &outcome);
    }
    // The search has to go back as it came.
    let outcome = run.say("Thank you. Say the version once more, without a search.")?;
    expect(outcome.is_done() && outcome.used.cost >= 10_000, "it didn't search, or couldn't go on", &outcome)
}

fn stop(model: Arc<dyn Model>) -> Result<Costs, String> {
    let agent = agent(model).build()?;
    let mut run = agent.start(Journal::in_memory())?;
    let stopper = run.stopper();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        stopper.stop();
    });
    let outcome = run.say("Write a story about a kettle, as long as you can.")?;
    let is_right = matches!(&outcome.status, Status::Stopped(why) if why == "someone stopped the run");
    // What was held counts here, which is more than it cost.
    expect(is_right, "it didn't stop", &outcome)
}

fn main() -> Result<(), String> {
    let is_claude = setting("OPENAI_BASE_URL").is_empty();
    let model = model(std::env::args().nth(1))?;
    println!("Cabasa {} with {}\n", env!("CARGO_PKG_VERSION"), model.name());
    let mut checks: Vec<(&str, Check)> = vec![
        ("streams an answer", text),
        ("calls two tools and uses their results", tools),
        ("gives JSON that fits a schema", output),
        ("waits for approval, and goes on in a new run", approval),
        ("hands a question to a sub-agent", helper),
        ("shortens a long conversation and keeps the facts", shorten),
        ("stops in the middle of an answer", stop),
        ("corrects an answer that fails a check", correct),
        ("sees a picture", picture),
        ("reads a PDF document", document),
        ("mends a program with the tools for files and commands", mend),
    ];
    if is_claude {
        checks.push(("reads the start of a request from the cache", cache));
        if model.name().contains("opus") {
            // Opus 5.6 has no fast mode.
            checks.push(("answers in fast mode, with Opus 5.5", |_| fast("claude-opus-5-5")));
        }
        checks.push(("searches the web, and goes on after it", |model| search(&model.name())));
    }
    let count = checks.len();
    let (mut failed, mut cost, mut tokens) = (0, 0, 0);
    for (name, check) in checks {
        match check(model.clone()) {
            Ok(used) => {
                cost += used.0;
                tokens += used.1;
                println!("ok      {} ({} tokens)", name, used.1);
            }
            Err(why) => {
                failed += 1;
                println!("FAILED  {}\n        {}", name, why);
            }
        }
    }
    println!("\nAt most {} tokens and ${:.3}.", tokens, cost as f64 / 1_000_000.0);
    if failed > 0 { Err(format!("{} of {} failed", failed, count)) } else { Ok(()) }
}
