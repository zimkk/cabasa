//! A chat in the terminal with Claude, which can read and write the files of one folder.
//!
//! `ANTHROPIC_API_KEY=... cargo run --example chat -- <folder>`

use cabasa::{Agent, Anthropic, Journal, Limits, files, terminal};

fn main() -> Result<(), String> {
    let folder = std::env::args().nth(1).ok_or("give a folder".to_string())?;
    let agent = Agent::new(Anthropic::from_env("claude-opus-5-6")?)
        .instructions("You help with the files in one folder. Look before you answer.")
        .tools(files::tools(&folder)?)
        .limits(Limits::new().dollars(2.0))
        .on_event(terminal::show)
        // Writing asks by default, and this answers at once.
        .approver(terminal::approve)
        .build()?;
    let mut run = agent.start(Journal::in_memory())?;
    while let Some(text) = terminal::ask("\n> ").filter(|text| !text.is_empty()) {
        let outcome = run.say(&text)?;
        println!("\n[{:?}, ${:.4} so far]", outcome.status, outcome.used.cost as f64 / 1e6);
    }
    Ok(())
}
