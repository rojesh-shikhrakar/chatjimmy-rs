mod ask;
mod batch;

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
#[derive(Parser)]
#[command(name = "chatjimmy", about = "Command-line client for chatjimmy.ai")]
struct Cli {
    #[command(subcommand)]
    cmd: Command,
    #[arg(long, global = true, default_value = chatjimmy::DEFAULT_MODEL)]
    model: String,
    /// System prompt
    #[arg(long, global = true, default_value = "")]
    system: String,
    #[arg(long, global = true, default_value_t = chatjimmy::DEFAULT_TOP_K)]
    top_k: u32,
    #[arg(long, global = true, default_value = chatjimmy::BASE_URL)]
    base_url: String,
}

#[derive(Subcommand)]
enum Command {
    /// Ask one question. Reads the prompt from stdin if PROMPT is `-` or omitted.
    Ask {
        prompt: Option<String>,
        /// Print text as it arrives
        #[arg(long)]
        stream: bool,
        /// Print stats as JSON to stderr
        #[arg(long)]
        stats: bool,
    },
    /// Run many prompts concurrently; one JSON record per request on stdout.
    Batch {
        /// Input file (default: stdin). One plain prompt or JSON request per line.
        file: Option<PathBuf>,
        #[arg(short, long, default_value_t = 16)]
        concurrency: usize,
    },
}

/// Request options shared by `ask` and `batch` (batch lines may override them).
pub struct Defaults {
    pub model: String,
    pub system_prompt: String,
    pub top_k: u32,
}

impl Defaults {
    pub fn request(&self, prompt: &str) -> chatjimmy::ChatRequest {
        chatjimmy::ChatRequest::new([chatjimmy::Message::user(prompt)])
            .model(&self.model)
            .system_prompt(&self.system_prompt)
            .top_k(self.top_k)
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // clap exits 2 on usage errors, which would collide with batch's "some requests failed".
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(u8::from(e.use_stderr()));
        }
    };
    match run(cli).await {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("chatjimmy: error: {msg}");
            ExitCode::from(1)
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode, String> {
    if !(cli.base_url.starts_with("http://") || cli.base_url.starts_with("https://")) {
        return Err(format!("--base-url must start with http:// or https://: {}", cli.base_url));
    }
    let client = chatjimmy::Client::builder()
        .base_url(&cli.base_url)
        .build()
        .map_err(|e| e.to_string())?;
    let defaults = Defaults { model: cli.model, system_prompt: cli.system, top_k: cli.top_k };
    match cli.cmd {
        Command::Ask { prompt, stream, stats } => {
            let prompt = match prompt {
                Some(p) if p != "-" => p,
                _ => read_stdin()?,
            };
            let prompt = strip_bom(&prompt).trim_end();
            if prompt.is_empty() {
                return Err("empty prompt".into());
            }
            ask::run(&client, prompt, &defaults, &ask::Opts { stream, stats }).await?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Batch { file, concurrency } => {
            let input = match file {
                Some(path) => std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
                None => read_stdin()?,
            };
            let mut out = std::io::stdout().lock();
            let lines = strip_bom(&input).lines().map(String::from);
            match batch::run_batch(&client, lines, &defaults, concurrency, &mut out).await {
                Ok(true) => Ok(ExitCode::SUCCESS),
                Ok(false) => Ok(ExitCode::from(2)),
                // The reader closed the pipe (e.g. `| head`): stop quietly.
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(ExitCode::SUCCESS),
                Err(e) => Err(e.to_string()),
            }
        }
    }
}

/// Windows tools often prepend a UTF-8 BOM, which would hide a leading `{`.
fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

fn read_stdin() -> Result<String, String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).map_err(|e| format!("stdin: {e}"))?;
    Ok(s)
}
