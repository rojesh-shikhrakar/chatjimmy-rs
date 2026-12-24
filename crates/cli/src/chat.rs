use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use chatjimmy::{Chunk, Client, Message};
use futures::StreamExt;

use crate::ask::{emit, Abort};
use crate::{context, Defaults};

// ponytail: bytes stand in for tokens, at 3 per token of the ~6k limit. English is ~5, but dense code
// can be ~2 and still go over: the server then sends nothing (`run` retries) or, with several messages,
// silently drops some from the middle (seen live: the first and newest stay). Count with the model's
// tokenizer if that matters.
const MAX_BYTES: usize = 18_000;
/// Each message also costs ~5 tokens of its own.
const MESSAGE_BYTES: usize = 15;

/// Interactive multi-turn chat: every request carries the history, minus the oldest messages once
/// it gets too long.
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
                let mut skip = excess(&history, &system);
                let result = loop {
                    if skip > 0 {
                        eprintln!("chatjimmy: warning: chat too long, sending without the oldest {skip} messages");
                    }
                    let older_pairs = (history.len() - skip) / 2;
                    match turn(client, &history[skip..], &system, d).await {
                        // The estimate was too low: leave out half of what is left, at least one pair.
                        Err(Abort::Empty(_)) if older_pairs > 0 => skip += older_pairs.div_ceil(2) * 2,
                        result => break result,
                    }
                };
                match result {
                    Ok(reply) => {
                        history.drain(..skip); // only now, so a failed turn costs no history
                        history.push(Message::assistant(reply));
                        files = attached;
                    }
                    Err(Abort::PipeClosed) => return Ok(()), // reader gone
                    Err(Abort::Empty(e) | Abort::Failed(e)) => {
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

/// How many of the oldest messages to leave out to fit `MAX_BYTES`: whole user/assistant pairs, never
/// the newest message.
fn excess(history: &[Message], system: &str) -> usize {
    let size = |m: &Message| m.content.len() + MESSAGE_BYTES;
    let fits = |skip: &usize| system.len() + history[*skip..].iter().map(size).sum::<usize>() <= MAX_BYTES;
    (0..history.len()).step_by(2).find(fits).unwrap_or(history.len() - 1)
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
