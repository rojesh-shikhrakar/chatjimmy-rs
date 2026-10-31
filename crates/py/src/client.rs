use std::time::Duration;

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;

use pyo3::sync::PyOnceLock;
use pyo3_async_runtimes::tokio::future_into_py as future;

use crate::errors::to_py_err;
use crate::stream::{item_to_py, BatchStream, ChatStream};
use crate::types::{ChatRequest, ChatResponse, HealthStatus, Model};

/// Seconds as a float, validated so `Duration::from_secs_f64` can never panic.
fn seconds(name: &str, v: f64) -> PyResult<Duration> {
    if v.is_finite() && v >= 0.0 {
        Ok(Duration::from_secs_f64(v))
    } else {
        Err(PyValueError::new_err(format!("{name} must be a finite number >= 0")))
    }
}

static WRAP: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

/// Like `future_into_py`, but returns a coroutine, so `asyncio.create_task(client.ask(..))` works
/// (it rejects plain futures). Cancelling the coroutine cancels the future and the Rust task.
fn future_into_py<'py, F, T>(py: Python<'py>, fut: F) -> PyResult<Bound<'py, PyAny>>
where
    F: std::future::Future<Output = PyResult<T>> + Send + 'static,
    T: for<'a> IntoPyObject<'a> + Send + 'static,
{
    let wrap = WRAP.get_or_try_init(py, || -> PyResult<Py<PyAny>> {
        let code = c"async def wrap(fut):\n    return await fut\n";
        let m = PyModule::from_code(py, code, c"_chatjimmy_wrap.py", c"_chatjimmy_wrap")?;
        Ok(m.getattr("wrap")?.unbind())
    })?;
    wrap.bind(py).call1((future(py, fut)?,))
}

/// Every item must be a `ChatRequest`; the error names the offending index.
fn extract_requests(requests: &Bound<'_, PyAny>) -> PyResult<Vec<chatjimmy::ChatRequest>> {
    let mut out = Vec::new();
    for (i, item) in requests.try_iter()?.enumerate() {
        let req: ChatRequest = item?
            .extract()
            .map_err(|_| PyTypeError::new_err(format!("requests[{i}] must be a ChatRequest")))?;
        out.push(req.to_core());
    }
    Ok(out)
}

/// Non-positive values mean 1, as in the core.
fn clamp(concurrency: i64) -> usize {
    usize::try_from(concurrency).unwrap_or(0).max(1)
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

    fn chat_many<'py>(
        &self,
        py: Python<'py>,
        requests: &Bound<'py, PyAny>,
        concurrency: i64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let client = self.inner.clone();
        let reqs = extract_requests(requests)?;
        let concurrency = clamp(concurrency);
        future_into_py(py, async move {
            let results = client.chat_many(reqs, concurrency).await;
            Python::attach(|py| {
                results.into_iter().map(|r| item_to_py(py, r)).collect::<PyResult<Vec<_>>>()
            })
        })
    }

    fn chat_many_stream(
        &self,
        requests: &Bound<'_, PyAny>,
        concurrency: i64,
    ) -> PyResult<BatchStream> {
        let reqs = extract_requests(requests)?;
        let stream = self.inner.chat_many_stream(reqs, clamp(concurrency));
        Ok(BatchStream::new(Box::pin(stream)))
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
