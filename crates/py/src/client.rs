use std::time::Duration;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use pyo3_async_runtimes::tokio::future_into_py;

use crate::errors::to_py_err;
use crate::stream::ChatStream;
use crate::types::{ChatRequest, ChatResponse, HealthStatus, Model};

/// Seconds as a float, validated so `Duration::from_secs_f64` can never panic.
fn seconds(name: &str, v: f64) -> PyResult<Duration> {
    if v.is_finite() && v >= 0.0 {
        Ok(Duration::from_secs_f64(v))
    } else {
        Err(PyValueError::new_err(format!("{name} must be a finite number >= 0")))
    }
}

#[pyclass(frozen, module = "chatjimmy")]
pub struct Client {
    pub(crate) inner: chatjimmy::Client,
}

#[pymethods]
impl Client {
    #[new]
    #[pyo3(signature = (base_url=None, connect_timeout=5.0, read_timeout=30.0, timeout=None, max_retries=3))]
    fn new(
        base_url: Option<String>,
        connect_timeout: f64,
        read_timeout: f64,
        timeout: Option<f64>,
        max_retries: i64,
    ) -> PyResult<Self> {
        let max_retries = u32::try_from(max_retries)
            .map_err(|_| PyValueError::new_err("max_retries must be >= 0"))?;
        let mut b = chatjimmy::Client::builder()
            .connect_timeout(seconds("connect_timeout", connect_timeout)?)
            .read_timeout(seconds("read_timeout", read_timeout)?)
            .max_retries(max_retries);
        if let Some(url) = base_url {
            b = b.base_url(&url);
        }
        if let Some(t) = timeout {
            b = b.timeout(seconds("timeout", t)?);
        }
        Ok(Self { inner: b.build().map_err(to_py_err)? })
    }

    fn ask<'py>(&self, py: Python<'py>, prompt: String) -> PyResult<Bound<'py, PyAny>> {
        let client = self.inner.clone();
        future_into_py(py, async move { client.ask(&prompt).await.map_err(to_py_err) })
    }

    fn chat<'py>(&self, py: Python<'py>, request: ChatRequest) -> PyResult<Bound<'py, PyAny>> {
        let client = self.inner.clone();
        let req = request.to_core();
        future_into_py(py, async move {
            client.chat(req).await.map(ChatResponse::from).map_err(to_py_err)
        })
    }

    /// Plain method returning an async iterator; connects on the first `__anext__`.
    fn chat_stream(&self, request: ChatRequest) -> ChatStream {
        ChatStream::new(self.inner.clone(), request.to_core())
    }

    fn health<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let client = self.inner.clone();
        future_into_py(py, async move {
            client.health().await.map(HealthStatus::from).map_err(to_py_err)
        })
    }

    fn models<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let client = self.inner.clone();
        future_into_py(py, async move {
            let models = client.models().await.map_err(to_py_err)?;
            Ok(models.into_iter().map(Model::from).collect::<Vec<_>>())
        })
    }
}
