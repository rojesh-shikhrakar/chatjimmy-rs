use std::io::{self, Write};

use chatjimmy::{Chunk, Client, Stats};
use futures::StreamExt;

use crate::Defaults;

pub struct Opts {
    pub stream: bool,
    pub stats: bool,
}

/// Why printing stopped early.
pub enum Abort {
    /// The reader closed stdout (e.g. `| head`): stop quietly.
    PipeClosed,
    /// The server sent nothing, so nothing was printed; usually the input was too long.
    Empty(String),
    Failed(String),
}

impl From<io::Error> for Abort {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::BrokenPipe {
            Abort::PipeClosed
        } else {
            Abort::Failed(e.to_string())
        }
    }
}

impl From<chatjimmy::Error> for Abort {
    fn from(e: chatjimmy::Error) -> Self {
        let msg = e.to_string();
        match e {
            chatjimmy::Error::EmptyResponse => Abort::Empty(msg),
            _ => Abort::Failed(msg),
        }
    }
}

/// Prints the reply to stdout (all at once, or as it arrives with `stream`), then a newline.
pub async fn run(client: &Client, prompt: &str, d: &Defaults, o: &Opts) -> Result<(), String> {
    quiet(print_reply(client, prompt, d, o).await)
}

/// A closed pipe counts as success.
pub fn quiet(r: Result<(), Abort>) -> Result<(), String> {
    match r {
        Ok(()) | Err(Abort::PipeClosed) => Ok(()),
        Err(Abort::Empty(msg) | Abort::Failed(msg)) => Err(msg),
    }
}

async fn print_reply(client: &Client, prompt: &str, d: &Defaults, o: &Opts) -> Result<(), Abort> {
    let req = d.request(prompt);
    let stats = if o.stream {
        let mut stream = client.chat_stream(req).await?;
        let mut stats = None;
        while let Some(chunk) = stream.next().await {
            match chunk? {
                Chunk::Text(t) => emit(&t)?,
                Chunk::Done(s) => stats = Some(s),
            }
        }
        stats
    } else {
        let r = client.chat(req).await?;
        emit(&r.text)?;
        r.stats
    };
    emit("\n")?;
    if let (true, Some(s)) = (o.stats, stats) {
        print_stats(&s);
    }
    Ok(())
}

pub fn emit(text: &str) -> io::Result<()> {
    let mut out = io::stdout();
    out.write_all(text.as_bytes())?;
    out.flush()
}

pub fn print_stats(s: &Stats) {
    eprintln!("{}", serde_json::to_string(s).expect("Stats serializes"));
}
