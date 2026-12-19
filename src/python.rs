//! Python bindings, exposed as the top-level `ime` extension module.
//!
//! A thin translation layer over the library API: paths and JSON-shaped
//! dicts in, dicts out. Usage errors surface as `ValueError`, runtime
//! errors as `RuntimeError`, mirroring the CLI exit-code split.

use std::path::Path;

use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict, PyList};
use serde_json::Value;

use crate::error::Error;
use crate::{info_path, read_metadata_path, set_metadata_path, wipe_metadata_path};

fn to_pyerr(err: Error) -> PyErr {
    match err {
        Error::Usage(message) => pyo3::exceptions::PyValueError::new_err(message),
        Error::Runtime(message) => pyo3::exceptions::PyRuntimeError::new_err(message),
    }
}

/// Convert a JSON value to the equivalent Python object.
fn value_to_py(py: Python<'_>, value: &Value) -> PyResult<Py<PyAny>> {
    match value {
        Value::Null => Ok(py.None()),
        Value::Bool(flag) => Ok(flag.into_pyobject(py).unwrap().to_owned().into_any().unbind()),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Ok(int.into_pyobject(py).unwrap().into_any().unbind())
            } else if let Some(uint) = number.as_u64() {
                Ok(uint.into_pyobject(py).unwrap().into_any().unbind())
            } else {
                Ok(number.as_f64().unwrap().into_pyobject(py).unwrap().into_any().unbind())
            }
        }
        Value::String(text) => Ok(text.into_pyobject(py).unwrap().into_any().unbind()),
        Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(value_to_py(py, item)?)?;
            }
            Ok(list.into_any().unbind())
        }
        Value::Object(map) => {
            let dict = PyDict::new(py);
            for (key, item) in map {
                dict.set_item(key, value_to_py(py, item)?)?;
            }
            Ok(dict.into_any().unbind())
        }
    }
}

/// Convert a Python object (dict/list/str/int/float/bool/None) to JSON.
fn value_from_py(object: &Bound<'_, PyAny>) -> PyResult<Value> {
    if object.is_none() {
        return Ok(Value::Null);
    }
    if let Ok(flag) = object.extract::<bool>() {
        return Ok(Value::Bool(flag));
    }
    if let Ok(int) = object.extract::<i64>() {
        return Ok(Value::Number(int.into()));
    }
    if let Ok(uint) = object.extract::<u64>() {
        return Ok(Value::Number(uint.into()));
    }
    if let Ok(float) = object.extract::<f64>() {
        return Ok(serde_json::json!(float));
    }
    if let Ok(text) = object.extract::<String>() {
        return Ok(Value::String(text));
    }
    if let Ok(list) = object.downcast::<PyList>() {
        let mut items = Vec::with_capacity(list.len());
        for item in list.iter() {
            items.push(value_from_py(&item)?);
        }
        return Ok(Value::Array(items));
    }
    if let Ok(dict) = object.downcast::<PyDict>() {
        let mut map = serde_json::Map::new();
        for (key, item) in dict.iter() {
            let key: String = key.extract().map_err(|_| pyo3::exceptions::PyTypeError::new_err("metadata payload keys must be strings"))?;
            map.insert(key, value_from_py(&item)?);
        }
        return Ok(Value::Object(map));
    }
    Err(pyo3::exceptions::PyTypeError::new_err("unsupported Python type in metadata payload"))
}

/// Read all metadata (standard EXIF tags plus the custom section) of an
/// image file as a dict: `{"exif": {...}, "custom": {...}}` (sections are
/// omitted when empty, exactly like the CLI's JSON output).
#[pyfunction]
fn read_metadata(path: String) -> PyResult<Py<PyAny>> {
    Python::with_gil(|py| {
        let value = read_metadata_path(Path::new(&path)).map_err(to_pyerr)?;
        value_to_py(py, &value)
    })
}

/// Print file facts (format, size, dimensions, animation flag, tag counts)
/// for an image file as a dict, without dumping the tags.
#[pyfunction]
fn info(path: String) -> PyResult<Py<PyAny>> {
    Python::with_gil(|py| {
        let value = info_path(Path::new(&path)).map_err(to_pyerr)?;
        value_to_py(py, &value)
    })
}

/// Merge a metadata payload into an image file in place. `payload` is a
/// dict with optional `"exif"` and/or `"custom"` sections (the same shape
/// as the CLI's `--set` JSON; `None`, `""`, `{}` and `[]` values delete
/// keys). Returns `{"changed": bool, "dropped_unknown_tags": int}`, or the
/// would-be metadata dict when `dry_run` is true.
#[pyfunction]
#[pyo3(signature = (path, payload, dry_run=false, backup=false))]
fn set_metadata(path: String, payload: Bound<'_, PyAny>, dry_run: bool, backup: bool) -> PyResult<Py<PyAny>> {
    let payload = value_from_py(&payload)?;
    Python::with_gil(|py| {
        let value = set_metadata_path(Path::new(&path), &payload, dry_run, backup).map_err(to_pyerr)?;
        value_to_py(py, &value)
    })
}

/// Remove all metadata (EXIF, custom keys, ICC profile, ancillary chunks)
/// from an image file in place. Returns the same summary as
/// `set_metadata`, or the would-be (empty) metadata when `dry_run` is true.
#[pyfunction]
#[pyo3(signature = (path, dry_run=false, backup=false))]
fn wipe_metadata(path: String, dry_run: bool, backup: bool) -> PyResult<Py<PyAny>> {
    Python::with_gil(|py| {
        let value = wipe_metadata_path(Path::new(&path), dry_run, backup).map_err(to_pyerr)?;
        value_to_py(py, &value)
    })
}

#[pymodule]
fn ime(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(read_metadata, m)?)?;
    m.add_function(wrap_pyfunction!(info, m)?)?;
    m.add_function(wrap_pyfunction!(set_metadata, m)?)?;
    m.add_function(wrap_pyfunction!(wipe_metadata, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
