//! `bench_live <name> <model> <runs>`, for bench/live/run.py. It takes the manual from the file `BENCH_MANUAL`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cabasa::{Agent, Anthropic, Event, Tool};

/// Stands for a database: 300 ms for each answer.
fn slowly(answer: String) -> Result<String, String> {
    std::thread::sleep(Duration::from_millis(300));
    Ok(answer)
}

fn number(text: &str) -> u64 {
    text.trim_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0)
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let manual = std::fs::read_to_string(std::env::var("BENCH_MANUAL").unwrap()).unwrap();
    let orders = Tool::read("find_orders", "Gives the ids of a customer's orders.")
        .text("customer", "The customer's id")
        .runs(|input| {
            let c = number(input.text("customer"));
            slowly(format!("O{}, O{}, O{}", c * 10 + 1, c * 10 + 2, c * 10 + 3))
        });
    let order = Tool::read("get_order", "Gives one order, with its price and its shipment's id.")
        .text("order", "The order's id")
        .runs(|input| {
            let o = number(input.text("order"));
            slowly(format!("order O{}: 1 kettle, {} dollars, shipment S{}", o, 20 + o * 7 % 50, o))
        });
    let shipment =
        Tool::read("get_shipment", "Says where a shipment is.").text("shipment", "The shipment's id").runs(|input| {
            slowly(format!(
                "shipment {}: arrives in {} days",
                input.text("shipment"),
                1 + number(input.text("shipment")) % 5
            ))
        });
    let used = Arc::new(Mutex::new([0u64; 5]));
    let first = Arc::new(Mutex::new(None));
    let (inner, inner_first) = (used.clone(), first.clone());
    let agent = Agent::new(Anthropic::from_env(&args[2])?)
        .instructions(&format!("{} {}", args[1], manual))
        .tool(orders)
        .tool(order)
        .tool(shipment)
        .max_tokens(4_000)
        .on_event(move |_, event| match event {
            Event::Text(_) => {
                inner_first.lock().unwrap().get_or_insert(Instant::now());
            }
            Event::Replied { usage, .. } => {
                let mut used = inner.lock().unwrap();
                for (slot, more) in
                    used.iter_mut().zip([1, usage.input, usage.cache_write, usage.cache_read, usage.output])
                {
                    *slot += more;
                }
            }
            _ => {}
        })
        .build()?;
    for i in 0..args[3].parse().unwrap() {
        let customer = 11 + i;
        let total: u64 = (1..4).map(|n| 20 + (customer * 10 + n) * 7 % 50).sum();
        let begun = Instant::now();
        let outcome = agent.run(&format!(
            "Customer C{} asks: when does each of my orders arrive, and what do they cost together? Look everything up.",
            customer
        ))?;
        let seconds = begun.elapsed().as_secs_f64();
        let is_right = outcome.text.contains(&total.to_string());
        let used = std::mem::take(&mut *used.lock().unwrap());
        first.lock().unwrap().take();
        println!("{} {} {} {} {} {} {}", seconds, is_right as u8, used[0], used[1], used[2], used[3], used[4]);
    }
    Ok(())
}
