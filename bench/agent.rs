//! `bench_agent <url> <turns> <runs at once> [folder for journals]`, for bench/run.py.

use std::time::Instant;

use cabasa::{Agent, Anthropic, Journal, Limits, Tool};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let turns: usize = args[2].parse().unwrap();
    let runs: usize = args[3].parse().unwrap();
    let add = Tool::read("add", "Adds two numbers.").integer("a", "One").integer("b", "Another").runs(|input| {
        let number = |name| input.get(name).and_then(|n| n.as_i64()).unwrap_or(0);
        Ok((number("a") + number("b")).to_string())
    });
    let agent = Agent::new(Anthropic::new(&format!("loop-{}", turns), "key").url(&args[1]))
        .instructions("Add.")
        .tool(add)
        .max_tokens(1024)
        .limits(Limits::new().turns(100_000).tool_calls(100_000).tokens(1_000_000_000))
        .build()
        .unwrap();
    let begun = Instant::now();
    std::thread::scope(|scope| {
        for i in 0..runs {
            let (agent, folder) = (&agent, args.get(4));
            scope.spawn(move || {
                let journal = match folder {
                    Some(folder) => Journal::create(&format!("{}/{}.jsonl", folder, i)).unwrap(),
                    None => Journal::in_memory(),
                };
                let outcome = agent.start(journal).unwrap().say("Go").unwrap();
                assert!(outcome.is_done() && outcome.text == "done", "{:?}", outcome.status);
                assert_eq!(outcome.used.turns as usize, turns + 1);
            });
        }
    });
    println!("{}", begun.elapsed().as_secs_f64());
}
