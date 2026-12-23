//! A chat in the terminal with Claude, which can read and write the files of one folder.
//!
//! `ANTHROPIC_API_KEY=... cargo run --example chat -- <folder>`

use std::io::{BufRead, Write};

use cabasa::{Agent, Answer, Anthropic, Event, Journal, Limits, files};

fn ask(question: &str) -> Option<String> {
    print!("{}", question);
    std::io::stdout().flush().ok()?;
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(count) if count > 0 => Some(line.trim().to_string()),
        _ => None,
    }
}

fn main() -> Result<(), String> {
    let folder = std::env::args().nth(1).ok_or("give a folder".to_string())?;
    let agent = Agent::new(Anthropic::from_env("claude-opus-5-6")?)
        .instructions("You help with the files in one folder. Look before you answer.")
        .tools(files::tools(&folder)?)
        .limits(Limits::new().dollars(2.0))
        .on_event(|_, event| match event {
            Event::Text(text) => {
                print!("{}", text);
                let _ = std::io::stdout().flush();
            }
            Event::Began { tool, input, .. } => println!("\n[{} {:?}]", tool, input.to_string()),
            _ => {}
        })
        // Writing asks by default, and this answers at once.
        .approver(|call| {
            // `{:?}` escapes control characters, so that the input can't rewrite the screen.
            println!("\n{:?}", call);
            match ask("Run it? [y/N] ") {
                Some(answer) if answer == "y" => Answer::Approve("the terminal".to_string()),
                _ => Answer::Reject("the terminal".to_string(), "The user said no.".to_string()),
            }
        })
        .build()?;
    let mut run = agent.start(Journal::in_memory())?;
    while let Some(text) = ask("\n> ") {
        if text.is_empty() {
            break;
        }
        let outcome = run.say(&text)?;
        if !outcome.is_done() {
            println!("\n{:?}", outcome.status);
        }
        println!("\n(${:.4} so far)", outcome.used.cost as f64 / 1_000_000.0);
    }
    Ok(())
}
