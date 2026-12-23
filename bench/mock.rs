//! A stand-in for the Messages API that costs no time of its own.
//!
//! `bench_mock <port> <delay in ms>`. The model `loop-<n>` calls the tool `add` until it has n results.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

fn answer(socket: TcpStream, delay: u64) -> Option<()> {
    socket.set_nodelay(true).ok()?;
    let mut writer = socket.try_clone().ok()?;
    let mut reader = BufReader::new(socket);
    loop {
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let line = line.trim().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            if let Some(value) = line.strip_prefix("content-length:") {
                length = value.trim().parse().ok()?;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).ok()?;
        let body = String::from_utf8(body).ok()?;
        let turns: usize = body.split("loop-").nth(1)?.split('"').next()?.parse().ok()?;
        let done = body.matches("\"tool_result\"").count();
        std::thread::sleep(std::time::Duration::from_millis(delay));
        let mut events = vec![format!(
            r#"{{"type":"message_start","message":{{"id":"m{done}","type":"message","role":"assistant","model":"m","content":[],"stop_reason":null,"stop_sequence":null,"usage":{{"input_tokens":100,"output_tokens":1}}}}}}"#
        )];
        let reason = if done < turns {
            events.push(format!(
                r#"{{"type":"content_block_start","index":0,"content_block":{{"type":"tool_use","id":"toolu_{done}","name":"add","input":{{}}}}}}"#
            ));
            events.push(format!(
                r#"{{"type":"content_block_delta","index":0,"delta":{{"type":"input_json_delta","partial_json":"{{\"a\":{done},\"b\":1}}"}}}}"#
            ));
            "tool_use"
        } else {
            events.push(r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.into());
            events
                .push(r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"done"}}"#.into());
            "end_turn"
        };
        events.push(r#"{"type":"content_block_stop","index":0}"#.into());
        events.push(format!(
            r#"{{"type":"message_delta","delta":{{"stop_reason":"{reason}","stop_sequence":null}},"usage":{{"output_tokens":20}}}}"#
        ));
        events.push(r#"{"type":"message_stop"}"#.into());
        let mut text = String::new();
        for event in &events {
            let name = event.split('"').nth(3)?;
            text.push_str(&format!("event: {name}\ndata: {event}\n\n"));
        }
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        write!(writer, "{head}{:x}\r\n{text}\r\n0\r\n\r\n", text.len()).ok()?;
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let delay = args[2].parse().unwrap();
    let listener = TcpListener::bind(format!("127.0.0.1:{}", args[1])).unwrap();
    for socket in listener.incoming().flatten() {
        std::thread::spawn(move || answer(socket, delay));
    }
}
