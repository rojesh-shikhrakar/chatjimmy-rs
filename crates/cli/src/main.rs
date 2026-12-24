mod ask;
mod batch;
mod chat;
mod context;
mod shell;
mod whole;

use std::collections::HashSet;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "chatjimmy", about = "Command-line client for chatjimmy.ai")]
// Bare `chatjimmy` shows help in a terminal, but reads the prompt when piped to.
#[command(arg_required_else_help = std::io::stdin().is_terminal())]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Command>,
    // Used when no subcommand is given: `chatjimmy "hi"` is `chatjimmy ask "hi"`.
    #[command(flatten)]
    ask: AskArgs,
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

#[derive(Args)]
struct AskArgs {
    /// Prompt to send; `-` or omitted reads it from stdin. Start it with '$ ' to get a shell
    /// command you can edit, then run with Enter. Attach files with @, as in 'explain @main.rs',
    /// or piped input with @- (neither works in prompts read from stdin)
    prompt: Option<String>,
    /// Print text as it arrives
    #[arg(long)]
    stream: bool,
    /// Print stats as JSON to stderr
    #[arg(long)]
    stats: bool,
    /// Read all of one long attached file (or @-, up to 400 KB), not just its start: asks about
    /// each part, then combines the answers. Good for finding things, rough for summaries, bad at
    /// counting. --stream and --stats apply to the final request
    #[arg(long)]
    whole: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Ask one question (the default; `ask` may be omitted)
    Ask(AskArgs),
    /// Interactive multi-turn chat; reads one message per line from stdin and remembers the
    /// conversation. Attach files with @. Set --system/--model/--top-k up front. `/reset` clears
    /// history and files, `/exit` quits.
    Chat,
    /// Run many prompts concurrently; one JSON record per request on stdout (or --resume FILE).
    Batch {
        /// Input file (default: stdin). One plain prompt or JSON request per line.
        file: Option<PathBuf>,
        #[arg(short, long, default_value_t = 16)]
        concurrency: usize,
        /// Write records to FILE instead of stdout. If FILE exists, keep its successful records
        /// and run only the rest, so an interrupted or partly failed batch can simply be rerun
        #[arg(long, value_name = "FILE")]
        resume: Option<PathBuf>,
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
    // Don't silently drop ask arguments placed before a subcommand (`chatjimmy hi chat`).
    if cli.cmd.is_some() && (cli.ask.prompt.is_some() || cli.ask.stream || cli.ask.stats || cli.ask.whole) {
        return Err("PROMPT, --stream, --stats and --whole can't come before a subcommand".into());
    }
    let mut defaults = Defaults { model: cli.model, system_prompt: cli.system, top_k: cli.top_k };
    match cli.cmd.unwrap_or(Command::Ask(cli.ask)) {
        Command::Ask(AskArgs { prompt, stream, stats, whole }) => {
            let (prompt, piped) = match prompt {
                Some(p) if p != "-" => (p, false),
                _ if whole => return Err("--whole needs the prompt as an argument".into()),
                _ => (read_stdin()?, true),
            };
            let prompt = strip_bom(&prompt).trim_end();
            if prompt.is_empty() {
                return Err("empty prompt".into());
            }
            let opts = ask::Opts { stream, stats };
            if let Some(question) = prompt.strip_prefix("$ ") {
                if whole {
                    return Err("--whole doesn't work with '$ ' prompts".into());
                }
                shell::run(&client, question, &defaults, stats, !piped).await?;
            } else if piped {
                // Often code or a diff, where `@Override` must not attach a file.
                ask::run(&client, prompt, &defaults, &opts).await?;
            } else if whole {
                whole::run(&client, prompt, defaults, &opts).await?;
            } else {
                let (prompt, files) = context::attach(Path::new("."), prompt, true)?;
                defaults.system_prompt = context::with_files(&defaults.system_prompt, &files);
                ask::run(&client, &prompt, &defaults, &opts).await?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Chat => {
            chat::run(&client, &defaults, std::io::stdin().lock()).await?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Batch { file, concurrency, resume } => {
            let input = match &file {
                Some(path) => std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?,
                None => read_stdin()?,
            };
            let lines: Vec<String> = strip_bom(&input).lines().map(String::from).collect();
            let (done, mut out): (_, Box<dyn Write>) = match &resume {
                Some(path) => {
                    // Where /dev/stdin exists, this also catches `--resume f < f`.
                    let source = file.as_deref().unwrap_or(Path::new("/dev/stdin")).canonicalize();
                    if source.is_ok_and(|s| path.canonicalize().is_ok_and(|p| p == s)) {
                        return Err(format!("{}: input and --resume are the same file", path.display()));
                    }
                    let (done, out) = batch::resume(path, &lines)?;
                    (done, Box::new(out))
                }
                None => (HashSet::new(), Box::new(std::io::stdout().lock())),
            };
            match batch::run_batch(&client, lines, &defaults, concurrency, &done, &mut out).await {
                Ok(true) => Ok(ExitCode::SUCCESS),
                Ok(false) => Ok(ExitCode::from(2)),
                // The reader closed the pipe (e.g. `| head`): stop quietly.
                Err(e) if resume.is_none() && e.kind() == std::io::ErrorKind::BrokenPipe => Ok(ExitCode::SUCCESS),
                Err(e) => Err(resume.map_or(e.to_string(), |p| format!("{}: {e}", p.display()))),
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
