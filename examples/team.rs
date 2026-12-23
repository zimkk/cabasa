//! An agent that hands parts of its work to two others, all within one budget. Its answer is JSON.
//!
//! `ANTHROPIC_API_KEY=... cargo run --example team -- <folder>`

use cabasa::{Agent, Anthropic, Journal, Json, Limits, Tool, files};

fn main() -> Result<(), String> {
    let folder = std::env::args().nth(1).ok_or("give a folder".to_string())?;
    // Of the file tools it gets those that only read.
    let mut reading = files::tools(&folder)?;
    reading.retain(|tool| tool.name() != "write_file");

    let reader = Agent::new(Anthropic::from_env("claude-haiku-5-5")?)
        .name("reader")
        .instructions("Read what the task names, and give the facts with the file that each comes from.")
        .tools(reading)
        .build()?;
    let critic = Agent::new(Anthropic::from_env("claude-opus-5-6")?)
        .name("critic")
        .instructions("Say what is wrong or missing in the text of the task.")
        .build()?;

    let schema = Json::parse(
        r#"{"type":"object","additionalProperties":false,"required":["summary","open_questions"],"properties":{
            "summary":{"type":"string"},"open_questions":{"type":"array","items":{"type":"string"}}}}"#,
    )
    .map_err(|error| error.to_string())?;
    let lead = Agent::new(Anthropic::from_env("claude-opus-5-6")?)
        .name("lead")
        .instructions("Have the reader look at the folder, draft a summary, and have the critic check it.")
        // Each task may use this much, and it comes out of the lead's own limits below.
        .tool(Tool::agent("reader", "Reads files.", reader, Limits::new().turns(20).dollars(0.20)))
        .tool(Tool::agent("critic", "Checks a draft.", critic, Limits::new().turns(2).dollars(0.30)))
        .output(schema)
        .limits(Limits::new().turns(40).dollars(1.50))
        .build()?;

    let outcome = lead.start(Journal::create("team.jsonl")?)?.say("What is in the folder `.`?")?;
    match &outcome.json {
        Some(json) => println!("{}", json),
        None => println!("{:?}", outcome),
    }
    Ok(())
}
