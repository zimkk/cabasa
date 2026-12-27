//! A help desk that works alone, as a company would run it. Each file in `inbox` is a ticket, and gets a run of its own.
//!
//! `ANTHROPIC_API_KEY=... cargo run --example desk -- <folder>`
//!
//! Start it as often as you like, from cron or on several machines that share the folder. Kill it whenever you like.
//! Each time it takes up what is new, and goes on with what was cut off or has been approved since:
//!
//! - `cabasa waiting <folder>/runs` shows what waits for a person, and `cabasa approve` lets it go on.
//! - `cabasa runs <folder>/runs` shows all tickets, and what each cost.

use std::io::Write;
use std::sync::Mutex;

use cabasa::{Agent, Anthropic, Backup, Budget, Journal, Limits, Policy, Status, Tool};

/// The security team owns this one. It needs no new build to change if you read it from a file instead.
const POLICY: &str = r#"{
    "rules": [
        { "tools": "refund", "when": { "dollars": { "at_least": 0, "at_most": 50 } }, "then": "allow", "because": "small" },
        { "tools": "refund", "when": { "dollars": { "at_least": 1000 } }, "then": "deny", "because": "Sales does those." }
    ],
    "max_calls": { "refund": 1 }
}"#;

fn main() -> Result<(), String> {
    let folder = std::env::args().nth(1).ok_or("give a folder".to_string())?;
    let day = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs() / 86_400);

    let order = Tool::read("look_up_order", "Gives an order. Call it before you say anything about an order.")
        .text("order", "The order's number")
        .seconds(20)
        .runs(|input| Ok(format!("Order {}: 1 kettle, 480 dollars, delivered on Monday", input.text("order"))));
    let payments = format!("{}/payments.txt", folder);
    let refund = Tool::write("refund", "Pays money back for an order.")
        .text("order", "The order's number")
        .number("dollars", "How much")
        .runs(move |input| {
            // Stands for the bank.
            let line = format!("order {}: {} dollars\n", input.text("order"), input.number("dollars"));
            let file = std::fs::OpenOptions::new().append(true).create(true).open(&payments);
            file.and_then(|mut file| file.write_all(line.as_bytes())).map_err(|error| error.to_string())?;
            Ok(format!("paid back {} dollars", input.number("dollars")))
        });

    // A cheap model reads the manual, and only its answer reaches the dear one.
    let manual = Tool::read("manual", "Gives the shop's rules for refunds.")
        .runs(|_| Ok("A broken kettle is paid back in full for 30 days.".to_string()));
    let clerk = Agent::new(Anthropic::from_env("claude-haiku-5-5")?)
        .name("clerk")
        .instructions("Answer from the manual, in one sentence.")
        .tool(manual)
        .build()?;

    let model = Backup::new(Anthropic::from_env("claude-opus-5-6")?).then(Anthropic::from_env("claude-sonnet-5-6")?);
    let agent = Agent::new(model)
        .name("desk")
        .instructions("You settle tickets of a kettle shop. Ask the clerk what the rules are. Then write the reply.")
        .tool(order)
        .tool(refund)
        .tool(Tool::agent("clerk", "Knows the rules.", clerk, Limits::new().turns(5).dollars(0.05)))
        .policy(Policy::parse(POLICY)?)
        .limits(Limits::new().turns(20).dollars(0.50))
        // For all tickets of a day together, on every machine.
        .budget(&Budget::file(&format!("{}/budget-{}.json", folder, day)).dollars(25.0))
        .build()?;

    let mut tickets = Vec::new();
    for entry in std::fs::read_dir(format!("{}/inbox", folder)).map_err(|error| format!("inbox: {}", error))? {
        tickets.push(entry.map_err(|error| error.to_string())?.path());
    }
    let tickets = Mutex::new(tickets);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                loop {
                    // Taken out of the lock before the work starts.
                    let next = tickets.lock().unwrap().pop();
                    let Some(ticket) = next else { break };
                    let name = ticket.file_stem().unwrap_or_default().to_string_lossy().to_string();
                    match work(&agent, &folder, &name, &ticket) {
                        Ok(line) => println!("{}: {}", name, line),
                        Err(why) => println!("{}: failed, and will be tried again: {}", name, why),
                    }
                }
            });
        }
    });
    Ok(())
}

fn work(agent: &Agent, folder: &str, name: &str, ticket: &std::path::Path) -> Result<String, String> {
    // If another process has this ticket, this fails, and nothing happens twice.
    let mut run = agent.start(Journal::at(&format!("{}/runs/{}.jsonl", folder, name))?)?;
    let outcome = if run.is_open() {
        run.resume()?
    } else if run.state().turns == 0 {
        run.say(&std::fs::read_to_string(ticket).map_err(|error| error.to_string())?)?
    } else {
        return Ok("done before".to_string());
    };
    Ok(match outcome.status {
        Status::Done => format!("${:.4}, {}", outcome.used.cost as f64 / 1e6, outcome.text),
        Status::Paused(calls) => format!("waits for a person: {:?}", calls),
        Status::Stopped(why) => format!("stopped: {}", why),
    })
}
