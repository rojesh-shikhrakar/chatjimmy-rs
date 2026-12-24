use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use chatjimmy::{Chunk, Client, Message};
use futures::StreamExt;

use crate::ask::{emit, Abort};
use crate::{context, Defaults};

/// Interactive multi-turn chat: every request carries the full history.
/// Files named with `@` are sent until others replace them; keeping all would exceed the input limit.
/// `/reset` clears both, `/exit` (or EOF) quits. The prompt goes to stderr and only on a terminal.
pub async fn run(client: &Client, d: &Defaults, input: impl BufRead) -> Result<(), String> {
    let tty = std::io::stdin().is_terminal();
    let mut history: Vec<Message> = Vec::new();
    let mut files = String::new();
    let prompt = || {
        if tty {
            eprint!("> ");
            let _ = std::io::stderr().flush();
        }
    };
    prompt();
    for line in input.lines() {
        let line = line.map_err(|e| format!("stdin: {e}"))?;
        match line.trim() {
            "" => {}
            "/exit" | "/quit" => break,
            "/reset" => {
                history.clear();
                files.clear();
                if tty {
                    eprintln!("(history cleared)");
                }
            }
            text => {
                let (text, new) = context::attach(Path::new("."), text, false)?;
                let attached = if new.is_empty() { files.clone() } else { new };
                let system = context::with_files(&d.system_prompt, &attached);
                history.push(Message::user(text));
                match turn(client, &history, &system, d).await {
                    Ok(reply) => {
                        history.push(Message::assistant(reply));
                        files = attached;
                    }
                    Err(Abort::PipeClosed) => return Ok(()), // reader gone
                    Err(Abort::Failed(e)) => {
                        history.pop(); // failed turn must not poison the context
                        eprintln!("chatjimmy: error: {e}");
                    }
                }
            }
        }
        prompt();
    }
    Ok(())
}

/// Streams the reply to stdout and returns it.
async fn turn(client: &Client, history: &[Message], system: &str, d: &Defaults) -> Result<String, Abort> {
    let mut req = d.request("").system_prompt(system);
    req.messages = history.to_vec();
    let mut stream = client.chat_stream(req).await?;
    let mut reply = String::new();
    while let Some(chunk) = stream.next().await {
        if let Chunk::Text(t) = chunk? {
            emit(&t)?;
            reply += &t;
        }
    }
    emit("\n")?;
    Ok(reply)
}
