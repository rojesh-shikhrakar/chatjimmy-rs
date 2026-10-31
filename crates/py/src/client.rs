use std::time::Duration;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::errors::to_py_err;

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
    #[allow(dead_code)] // used by the async methods (Task 2)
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
}
