//! Needs no key and no network: a script stands in for the model.
//!
//! `cargo run --example offline`, and then what it prints.

use cabasa::{Agent, Journal, Limits, Policy, Script, Status, Tool};

fn main() -> Result<(), String> {
    let path = "offline.jsonl";
    let lookup = Tool::read("lookup_order", "Gives an order.")
        .text("order", "The order's number")
        .runs(|input| Ok(format!("Order {}: 1 kettle, $480, arrived broken", input.text("order"))));
    let refund = Tool::write("refund", "Pays money back.")
        .text("order", "The order's number")
        .number("dollars", "How much")
        .runs(|input| Ok(format!("Refunded order {}", input.text("order"))));

    let is_new = !std::path::Path::new(path).exists();
    let model = if is_new {
        Script::new().calls(&[("a", "lookup_order", r#"{"order":"1042"}"#)]).calls(&[(
            "b",
            "refund",
            r#"{"order":"1042","dollars":480}"#,
        )])
    } else {
        Script::new().says("Your refund is dealt with.")
    };
    let agent = Agent::new(model)
        .name("support")
        .tools(vec![lookup, refund])
        .policy(Policy::parse(include_str!("../policies/support.json"))?)
        .limits(Limits::new().turns(10).tokens(50_000))
        .build()?;

    let outcome = if is_new {
        agent.start(Journal::create(path)?)?.say("Order 1042 came broken. I want my money back.")?
    } else {
        agent.start(Journal::open(path)?)?.resume()?
    };
    match outcome.status {
        Status::Done => println!("{}\n\nNow try: cargo run --bin cabasa -- verify {}", outcome.text, path),
        Status::Stopped(why) => println!("Stopped: {}", why),
        Status::Paused(calls) => {
            for call in calls.iter() {
                println!("Waits for you: {:?}", call);
            }
            println!("\nNow try, in this order:");
            println!("  cargo run --bin cabasa -- show {}", path);
            println!("  cargo run --bin cabasa -- approve {} {}", path, calls[0].key);
            println!("  cargo run --example offline");
        }
    }
    Ok(())
}
