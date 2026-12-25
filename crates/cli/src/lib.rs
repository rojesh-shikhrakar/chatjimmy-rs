//! Library behind the `chatjimmy` command, for other Rust tools.
//!
//! Each module is one feature of the CLI: `ask` prints a reply, `context` attaches `@file`s to a
//! prompt, `shell` suggests a command, `whole` answers about a long file, `chat` keeps a
//! conversation within the input limit, and `batch` runs many prompts into JSONL.
//! Functions write to stdout/stderr like the CLI does; call the `chatjimmy` client directly for
//! anything that should not print.

pub mod ask;
pub mod batch;
pub mod chat;
pub mod context;
pub mod shell;
pub mod whole;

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
