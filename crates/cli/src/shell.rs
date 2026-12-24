//! `chatjimmy "$ question"`: suggest one shell command, let the user edit it, run it on Enter.

use std::io::IsTerminal;

use chatjimmy::Client;

use crate::ask::{emit, print_stats, quiet};
use crate::Defaults;

/// Bash supplies the line editor (`read -e -i`), so no line-editing dependency is needed.
const EDIT_AND_RUN: &str = r#"IFS= read -rep '$ ' -i "$1" cmd || exit 130; eval "$cmd""#;

/// On a terminal, never returns on success: the process becomes the command and exits with its
/// status. Otherwise prints the command without running it. `stdin_free`: see `context::attach`.
pub async fn run(client: &Client, question: &str, d: &Defaults, stats: bool, stdin_free: bool) -> Result<(), String> {
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    let (question, context) = crate::context::gather(&cwd, question, stdin_free)?;
    let system = format!(
        "You translate requests into one bash command for {}. Reply with only the command, on a \
         single line. No explanation, no markdown, no comments.\n{}\n\n{context}",
        std::env::consts::OS,
        d.system_prompt
    );
    let req = d.request(&question).system_prompt(system.trim_end());
    let r = client.chat(req).await.map_err(|e| e.to_string())?;
    if let (true, Some(s)) = (stats, &r.stats) {
        print_stats(s);
    }
    let cmd = extract(&r.text).ok_or_else(|| format!("no single command in reply: {:?}", r.text))?;

    #[cfg(unix)]
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        use std::os::unix::process::CommandExt;
        // exec, not spawn: Ctrl-C and job control then act on the command itself.
        let e = std::process::Command::new("bash").args(["-c", EDIT_AND_RUN, "chatjimmy", cmd]).exec();
        return Err(format!("bash: {e}"));
    }
    quiet(emit(&format!("{cmd}\n")).map_err(Into::into))
}

/// The command in a reply, without code fences, backticks or a `$ ` prompt. `None` unless it is
/// exactly one line free of control characters, which could disguise what Enter would run.
fn extract(reply: &str) -> Option<&str> {
    let body = match reply.split_once("```") {
        // Drop the rest of the opening fence line (`bash`), unless the fence is all on one line.
        Some((_, rest)) => {
            let inner = rest.split_once("```").map_or(rest, |(inner, _)| inner);
            inner.split_once('\n').map_or(inner, |(_, code)| code)
        }
        None => reply,
    };
    let mut cmd = body.trim();
    if let Some(inner) = cmd.strip_prefix('`').and_then(|c| c.strip_suffix('`')) {
        if !inner.contains('`') {
            cmd = inner.trim();
        }
    }
    let cmd = cmd.strip_prefix("$ ").unwrap_or(cmd).trim();
    (!cmd.is_empty() && !cmd.chars().any(char::is_control)).then_some(cmd)
}

#[cfg(test)]
mod tests {
    use super::extract;

    #[test]
    fn extracts_one_command() {
        for reply in ["ls -a\n", "`ls -a`", "$ ls -a", "```bash\nls -a\n```", "Try:\n```\n$ ls -a\n```\nDone.", "```ls -a```"] {
            assert_eq!(extract(reply), Some("ls -a"), "{reply:?}");
        }
        assert_eq!(extract("`a` && `b`"), Some("`a` && `b`"));
        for reply in ["", "``", "cd x\nls", "```\ncd x\nls\n```", "ls\u{1b}[2K", "ls\rrm x"] {
            assert_eq!(extract(reply), None, "{reply:?}");
        }
    }
}
