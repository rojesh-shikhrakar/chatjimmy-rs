use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;

create_exception!(chatjimmy, ChatJimmyError, PyException);
create_exception!(chatjimmy, HttpError, ChatJimmyError);
create_exception!(chatjimmy, StatusError, ChatJimmyError);
create_exception!(chatjimmy, EmptyResponseError, ChatJimmyError);
create_exception!(chatjimmy, BadStatsError, ChatJimmyError);
create_exception!(chatjimmy, DecodeError, ChatJimmyError);

/// Map a core error onto the exception hierarchy. `StatusError` also gets `.code` and `.body`
/// (set on the instance: abi3 on Python < 3.12 cannot subclass exceptions with `#[pyclass]`).
pub fn to_py_err(e: chatjimmy::Error) -> PyErr {
    let msg = e.to_string();
    match e {
        chatjimmy::Error::Http(_) => HttpError::new_err(msg),
        chatjimmy::Error::Status { code, body } => {
            let err = StatusError::new_err(msg);
            Python::attach(|py| {
                let v = err.value(py);
                // Setting attributes on a fresh exception instance cannot fail in practice.
                let _ = v.setattr("code", code);
                let _ = v.setattr("body", body);
            });
            err
        }
        chatjimmy::Error::EmptyResponse => EmptyResponseError::new_err(msg),
        chatjimmy::Error::BadStats(_) => BadStatsError::new_err(msg),
        chatjimmy::Error::Decode => DecodeError::new_err(msg),
        // The core error enum is non_exhaustive; unknown future variants map to the base class.
        _ => ChatJimmyError::new_err(msg),
    }
}
