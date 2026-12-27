//! For agents that a person talks to in a terminal.

use std::io::{BufRead, Write};

use crate::agent::{Answer, Event};
use crate::state::Call;

/// Prints a question, and gives the line that comes back. `None` if there is nobody.
pub fn ask(question: &str) -> Option<String> {
    print!("{}", question);
    std::io::stdout().flush().ok()?;
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(count) if count > 0 => Some(line.trim().to_string()),
        _ => None,
    }
}

/// Asks whether a call may run, as `.approver(terminal::approve)`. If there is nobody, the run pauses.
pub fn approve(call: &Call) -> Answer {
    // `{:?}` escapes control characters, so that the input can't rewrite the screen.
    println!("\nMay this run? {:?}", call);
    match ask("[y/N, or why not] ") {
        Some(answer) if answer == "y" || answer == "yes" => Answer::Approve("the terminal".to_string()),
        Some(answer) if answer.len() > 3 => Answer::Reject("the terminal".to_string(), answer),
        Some(_) => Answer::Reject("the terminal".to_string(), "The user said no.".to_string()),
        None => Answer::Later,
    }
}

/// Shows an answer as it comes, and each call, as `.on_event(terminal::show)`.
pub fn show(agent: &str, event: &Event<'_>) {
    match event {
        Event::Text(text) => {
            // The model could write control characters too.
            let safe: String = text.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect();
            print!("{}", safe);
            let _ = std::io::stdout().flush();
        }
        Event::Began { tool, input, .. } => println!("\n[{}: {} {:?}]", agent, tool, input.to_string()),
        Event::Retrying { why, seconds } => println!("\n[{}: again in {} s: {:?}]", agent, seconds, why),
        _ => {}
    }
}
