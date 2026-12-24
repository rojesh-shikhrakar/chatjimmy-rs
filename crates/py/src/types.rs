use pyo3::prelude::*;

#[pyclass(frozen, from_py_object, module = "chatjimmy")]
#[derive(Clone)]
pub struct Message {
    #[pyo3(get)]
    pub role: String,
    #[pyo3(get)]
    pub content: String,
}

#[pymethods]
impl Message {
    // No free-form constructor: the core only knows these three roles.
    #[staticmethod]
    fn user(content: String) -> Self {
        Self { role: "user".into(), content }
    }
    #[staticmethod]
    fn assistant(content: String) -> Self {
        Self { role: "assistant".into(), content }
    }
    #[staticmethod]
    fn system(content: String) -> Self {
        Self { role: "system".into(), content }
    }
    fn __repr__(&self) -> String {
        format!("Message(role={:?}, content={:?})", self.role, self.content)
    }
}

#[pyclass(frozen, from_py_object, module = "chatjimmy")]
#[derive(Clone)]
pub struct Attachment {
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub size: u64,
    #[pyo3(get)]
    pub content: String,
}

#[pymethods]
impl Attachment {
    #[new]
    fn new(name: String, size: u64, content: String) -> Self {
        Self { name, size, content }
    }
}

#[pyclass(frozen, from_py_object, module = "chatjimmy")]
#[derive(Clone)]
pub struct ChatRequest {
    #[pyo3(get)]
    pub messages: Vec<Message>,
    #[pyo3(get)]
    pub model: String,
    #[pyo3(get)]
    pub system_prompt: String,
    #[pyo3(get)]
    pub top_k: u32,
    #[pyo3(get)]
    pub attachment: Option<Attachment>,
}

#[pymethods]
impl ChatRequest {
    #[new]
    #[pyo3(signature = (messages, model="llama3.1-8B".to_string(), system_prompt=String::new(), top_k=8, attachment=None))]
    fn new(
        messages: Vec<Message>,
        model: String,
        system_prompt: String,
        top_k: u32,
        attachment: Option<Attachment>,
    ) -> Self {
        Self { messages, model, system_prompt, top_k, attachment }
    }
}

impl ChatRequest {
    pub fn to_core(&self) -> chatjimmy::ChatRequest {
        let messages = self
            .messages
            .iter()
            .map(|m| match m.role.as_str() {
                "assistant" => chatjimmy::Message::assistant(&m.content),
                "system" => chatjimmy::Message::system(&m.content),
                _ => chatjimmy::Message::user(&m.content),
            });
        let mut req = chatjimmy::ChatRequest::new(messages)
            .model(&self.model)
            .system_prompt(&self.system_prompt)
            .top_k(self.top_k);
        if let Some(a) = &self.attachment {
            req = req.attachment(chatjimmy::Attachment {
                name: a.name.clone(),
                size: a.size,
                content: a.content.clone(),
            });
        }
        req
    }
}

macro_rules! py_stats {
    ($($field:ident: $ty:ty),* $(,)?) => {
        #[pyclass(frozen, module = "chatjimmy")]
        #[derive(Clone)]
        pub struct Stats {
            $(#[pyo3(get)] pub $field: $ty,)*
        }
        impl From<chatjimmy::Stats> for Stats {
            fn from(s: chatjimmy::Stats) -> Self {
                Self { $($field: s.$field,)* }
            }
        }
    };
}

py_stats! {
    created_at: f64, done: bool, done_reason: String, total_duration: f64, ttft: f64,
    prefill_tokens: u64, prefill_rate: f64, decode_tokens: u64, decode_rate: f64,
    total_tokens: u64, total_time: f64, roundtrip_time: f64, topk: u64, status: u64,
    reason: String,
}

#[pyclass(frozen, module = "chatjimmy")]
#[derive(Clone)]
pub struct ChatResponse {
    #[pyo3(get)]
    pub text: String,
    #[pyo3(get)]
    pub stats: Option<Stats>,
}

impl From<chatjimmy::ChatResponse> for ChatResponse {
    fn from(r: chatjimmy::ChatResponse) -> Self {
        Self { text: r.text, stats: r.stats.map(Stats::from) }
    }
}

#[pyclass(frozen, module = "chatjimmy")]
#[derive(Clone)]
pub struct Model {
    #[pyo3(get)]
    pub id: String,
    #[pyo3(get)]
    pub object: String,
    #[pyo3(get)]
    pub created: u64,
    #[pyo3(get)]
    pub owned_by: String,
}

impl From<chatjimmy::Model> for Model {
    fn from(m: chatjimmy::Model) -> Self {
        Self { id: m.id, object: m.object, created: m.created, owned_by: m.owned_by }
    }
}

#[pyclass(frozen, module = "chatjimmy")]
#[derive(Clone)]
pub struct HealthStatus {
    #[pyo3(get)]
    pub status: String,
    #[pyo3(get)]
    pub nextjs: String,
    #[pyo3(get)]
    pub backend: String,
    #[pyo3(get)]
    pub backend_status: u64,
    #[pyo3(get)]
    pub timestamp: String,
}

#[pymethods]
impl HealthStatus {
    #[getter]
    fn healthy(&self) -> bool {
        self.status == "ok" && self.backend == "healthy"
    }
}

impl From<chatjimmy::HealthStatus> for HealthStatus {
    fn from(h: chatjimmy::HealthStatus) -> Self {
        Self {
            status: h.status,
            nextjs: h.nextjs,
            backend: h.backend,
            backend_status: h.backend_status,
            timestamp: h.timestamp,
        }
    }
}
