//! Python bindings, enabled with the `python` cargo feature.
//!
//! This builds the native `_binwalk3` extension. The `binwalk3` Python module
//! (python/binwalk3.py) wraps it with the API of the Python `binwalk` v2 module.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use crate::binwalk::Binwalk;
use crate::signatures::common::SignatureResult;

/// A plain, GIL-free copy of a SignatureResult, so results can leave `detach`.
struct Hit {
    offset: usize,
    id: String,
    size: usize,
    name: String,
    confidence: u8,
    description: String,
    always_display: bool,
    extraction_declined: bool,
}

impl From<&SignatureResult> for Hit {
    fn from(r: &SignatureResult) -> Hit {
        Hit {
            offset: r.offset,
            id: r.id.clone(),
            size: r.size,
            name: r.name.clone(),
            confidence: r.confidence,
            description: r.description.clone(),
            always_display: r.always_display,
            extraction_declined: r.extraction_declined,
        }
    }
}

/// A plain, GIL-free copy of an ExtractionResult.
struct Extraction {
    id: String,
    size: Option<usize>,
    success: bool,
    extractor: String,
    do_not_recurse: bool,
    output_directory: String,
}

fn hit_to_dict(py: Python<'_>, hit: &Hit) -> PyResult<Py<PyAny>> {
    let dict = PyDict::new(py);
    dict.set_item("offset", hit.offset)?;
    dict.set_item("id", &hit.id)?;
    dict.set_item("size", hit.size)?;
    dict.set_item("name", &hit.name)?;
    dict.set_item("confidence", hit.confidence)?;
    dict.set_item("description", &hit.description)?;
    dict.set_item("always_display", hit.always_display)?;
    dict.set_item("extraction_declined", hit.extraction_declined)?;
    Ok(dict.into_any().unbind())
}

/// Scan `data` for file signatures and return one dict per match.
///
/// `include` and `exclude` optionally filter the signatures by name, e.g. `["cpio"]`.
/// The scan runs with the GIL released.
#[pyfunction]
#[pyo3(signature = (data, include=None, exclude=None))]
fn scan(
    py: Python<'_>,
    data: &[u8],
    include: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
) -> PyResult<Vec<Py<PyAny>>> {
    let hits = py
        .detach(|| -> Result<Vec<Hit>, String> {
            let binwalker = Binwalk::configure(None, None, include, exclude, None, false)
                .map_err(|_| "failed to configure binwalk".to_string())?;
            Ok(binwalker.scan(data).iter().map(Hit::from).collect())
        })
        .map_err(PyRuntimeError::new_err)?;

    hits.iter().map(|hit| hit_to_dict(py, hit)).collect()
}

/// Scan the file at `path`, and if `extract` is true, run the extractors into `output_directory`.
///
/// Returns a dict with `file_map` (a list of signature dicts, as from `scan`) and
/// `extractions` (a dict from signature id to extraction info).
#[pyfunction]
#[pyo3(signature = (path, output_directory=None, include=None, exclude=None, extract=false))]
fn analyze(
    py: Python<'_>,
    path: String,
    output_directory: Option<String>,
    include: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
    extract: bool,
) -> PyResult<Py<PyAny>> {
    let extraction_directory = if extract { output_directory } else { None };

    let (hits, extractions) = py
        .detach(|| -> Result<(Vec<Hit>, Vec<Extraction>), String> {
            // With an output directory, configure() links the target into it, and extraction
            // then runs from that link.
            let binwalker = Binwalk::configure(
                Some(path),
                extraction_directory,
                include,
                exclude,
                None,
                false,
            )
            .map_err(|_| "failed to configure binwalk".to_string())?;

            let analysis = binwalker.analyze(&binwalker.base_target_file.clone(), extract);
            let hits = analysis.file_map.iter().map(Hit::from).collect();
            let extractions = analysis
                .extractions
                .into_iter()
                .map(|(id, e)| Extraction {
                    id,
                    size: e.size,
                    success: e.success,
                    extractor: e.extractor,
                    do_not_recurse: e.do_not_recurse,
                    output_directory: e.output_directory,
                })
                .collect();
            Ok((hits, extractions))
        })
        .map_err(PyRuntimeError::new_err)?;

    let file_map = PyList::empty(py);
    for hit in &hits {
        file_map.append(hit_to_dict(py, hit)?)?;
    }

    let extraction_dict = PyDict::new(py);
    for e in &extractions {
        let info = PyDict::new(py);
        info.set_item("size", e.size)?;
        info.set_item("success", e.success)?;
        info.set_item("extractor", &e.extractor)?;
        info.set_item("do_not_recurse", e.do_not_recurse)?;
        info.set_item("output_directory", &e.output_directory)?;
        extraction_dict.set_item(&e.id, info)?;
    }

    let result = PyDict::new(py);
    result.set_item("file_map", file_map)?;
    result.set_item("extractions", extraction_dict)?;
    Ok(result.into_any().unbind())
}

#[pymodule]
fn _binwalk3(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(scan, m)?)?;
    m.add_function(wrap_pyfunction!(analyze, m)?)?;
    Ok(())
}
