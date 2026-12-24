mod client;
mod errors;
mod stream;
mod types;

use pyo3::prelude::*;

#[pymodule]
mod _chatjimmy {
    #[pymodule_export]
    use super::client::Client;
    #[pymodule_export]
    use super::stream::{BatchStream, ChatStream};
    #[pymodule_export]
    use super::errors::{
        BadStatsError, ChatJimmyError, DecodeError, EmptyResponseError, HttpError, StatusError,
    };
    #[pymodule_export]
    use super::types::{
        Attachment, ChatRequest, ChatResponse, HealthStatus, Message, Model, Stats,
    };
}
