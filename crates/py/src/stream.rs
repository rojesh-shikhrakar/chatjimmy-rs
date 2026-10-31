use std::sync::{Arc, Mutex};

use futures::StreamExt;
use pyo3::exceptions::PyStopAsyncIteration;
use pyo3::prelude::*;
use pyo3_async_runtimes::tokio::future_into_py;

use crate::errors::to_py_err;
use crate::types::Stats;

enum State {
    /// Not connected yet: the connection opens on the first `__anext__`.
    Pending(chatjimmy::Client, chatjimmy::ChatRequest),
    Active(chatjimmy::ChatStream),
    Done,
}

/// Async iterator over text chunks. `stats` is `None` until the stream ends.
#[pyclass(module = "chatjimmy")]
pub struct ChatStream {
    state: Arc<tokio::sync::Mutex<State>>,
    stats: Arc<Mutex<Option<Stats>>>,
}

impl ChatStream {
    pub fn new(client: chatjimmy::Client, req: chatjimmy::ChatRequest) -> Self {
        Self {
            state: Arc::new(tokio::sync::Mutex::new(State::Pending(client, req))),
            stats: Arc::new(Mutex::new(None)),
        }
    }
}

#[pymethods]
impl ChatStream {
    fn __aiter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __anext__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let state = self.state.clone();
        let stats = self.stats.clone();
        future_into_py(py, async move {
            let mut st = state.lock().await;
            loop {
                match &mut *st {
                    State::Pending(..) => {
                        let State::Pending(client, req) = std::mem::replace(&mut *st, State::Done)
                        else {
                            unreachable!()
                        };
                        // On failure the state stays Done, so the next call ends the iteration.
                        *st = State::Active(client.chat_stream(req).await.map_err(to_py_err)?);
                    }
                    State::Active(stream) => match stream.next().await {
                        Some(Ok(chatjimmy::Chunk::Text(t))) => return Ok(t),
                        Some(Ok(chatjimmy::Chunk::Done(s))) => {
                            *stats.lock().unwrap() = Some(s.into());
                        }
                        Some(Err(e)) => {
                            *st = State::Done;
                            return Err(to_py_err(e));
                        }
                        None => {
                            *st = State::Done;
                            return Err(PyStopAsyncIteration::new_err(()));
                        }
                    },
                    State::Done => return Err(PyStopAsyncIteration::new_err(())),
                }
            }
        })
    }

    #[getter]
    fn stats(&self) -> Option<Stats> {
        self.stats.lock().unwrap().clone()
    }
}

type BatchItems = std::pin::Pin<
    Box<dyn futures::Stream<Item = (usize, chatjimmy::Result<chatjimmy::ChatResponse>)> + Send>,
>;

/// Converts a batch result into a Python value: a `ChatResponse`, or the exception instance.
pub fn item_to_py(
    py: Python<'_>,
    res: chatjimmy::Result<chatjimmy::ChatResponse>,
) -> PyResult<Py<PyAny>> {
    Ok(match res {
        Ok(r) => Py::new(py, crate::types::ChatResponse::from(r))?.into_any(),
        Err(e) => to_py_err(e).into_value(py).into_any(),
    })
}

/// Async iterator of `(index, ChatResponse | ChatJimmyError)` in completion order.
#[pyclass(module = "chatjimmy")]
pub struct BatchStream {
    items: Arc<tokio::sync::Mutex<Option<BatchItems>>>,
}

impl BatchStream {
    pub fn new(items: BatchItems) -> Self {
        Self { items: Arc::new(tokio::sync::Mutex::new(Some(items))) }
    }
}

#[pymethods]
impl BatchStream {
    fn __aiter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __anext__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let items = self.items.clone();
        future_into_py(py, async move {
            let mut guard = items.lock().await;
            let next = match guard.as_mut() {
                Some(s) => s.next().await,
                None => None,
            };
            match next {
                Some((i, res)) => Python::attach(|py| {
                    let value = item_to_py(py, res)?;
                    Ok::<_, PyErr>(Py::<PyAny>::from((i, value).into_pyobject(py)?.into_any()))
                }),
                None => {
                    *guard = None;
                    Err(PyStopAsyncIteration::new_err(()))
                }
            }
        })
    }
}
