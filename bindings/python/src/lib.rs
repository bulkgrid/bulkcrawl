use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

#[pyfunction]
fn is_browser_challenge(input: &str) -> PyResult<bool> {
    let block: Option<bulkcrawl::access::AccessBlock> =
        serde_json::from_str(input).map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(bulkcrawl::access::is_browser_challenge(block.as_ref()))
}

#[pyfunction]
fn crawl_url_json(py: Python<'_>, url: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        bulkcrawl::crawl_url_json(url, options)
            .await
            .map_err(|error| PyValueError::new_err(error.to_string()))
    })
}

use bulkcrawl::{discovery, urls};

#[pyfunction]
fn fetch_text_json(py: Python<'_>, url: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        bulkcrawl::http::fetch_text_json(url, options, Default::default())
            .await
            .map_err(|e| PyValueError::new_err(e.to_string()))
    })
}

#[pyfunction]
fn map_json(py: Python<'_>, url: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        discovery::map_json(url, options, Default::default())
            .await
            .map_err(|e| PyValueError::new_err(e.to_string()))
    })
}

#[pyfunction]
fn normalize_url(input: &str, options: &str) -> PyResult<Option<String>> {
    let opts = serde_json::from_str(options).map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(urls::normalize_url(input, &opts))
}

#[pyfunction]
#[pyo3(signature = (input, base=None))]
fn normalize_identity_url(input: &str, base: Option<&str>) -> Option<String> {
    urls::normalize_identity_url(input, base)
}

#[pyfunction]
fn get_queryless_url(input: &str) -> Option<String> {
    urls::get_queryless_url(input)
}

#[pyfunction]
#[pyo3(signature = (input, base=None))]
fn is_crawlable_content_url(input: &str, base: Option<&str>) -> bool {
    urls::is_crawlable_content_url(input, base)
}

#[pyfunction]
fn generate_content_hash(content: &str) -> String {
    urls::generate_content_hash(content)
}

#[pyfunction]
#[pyo3(signature = (input, includes=None, excludes=None))]
fn matches_url_path_filters(
    input: &str,
    includes: Option<Vec<String>>,
    excludes: Option<Vec<String>>,
) -> bool {
    urls::matches_url_path_filters(
        input,
        includes.as_deref().unwrap_or_default(),
        excludes.as_deref().unwrap_or_default(),
    )
}

#[pyfunction]
fn is_url_within_crawl_scope(options: &str) -> PyResult<bool> {
    let opts = serde_json::from_str(options).map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(urls::is_url_within_crawl_scope(&opts))
}

#[pyclass]
struct NativeBatch {
    inner: std::sync::Arc<bulkcrawl::batch::CrawlBatch>,
}

#[pymethods]
impl NativeBatch {
    fn next_json<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let batch = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            batch
                .next_json()
                .await
                .map_err(|e| PyValueError::new_err(e.to_string()))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let batch = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            batch
                .close()
                .await
                .map_err(|e| PyValueError::new_err(e.to_string()))
        })
    }
}

#[pyfunction]
fn start_batch(
    py: Python<'_>,
    urls: Vec<String>,
    options: String,
    concurrency: usize,
) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let opts =
            serde_json::from_str(&options).map_err(|e| PyValueError::new_err(e.to_string()))?;
        let batch = bulkcrawl::batch::CrawlBatch::start(urls, opts, concurrency)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(NativeBatch {
            inner: std::sync::Arc::new(batch),
        })
    })
}

#[pyfunction]
fn summarize_paths_json(urls: Vec<String>, options: &str) -> PyResult<String> {
    discovery::summarize_paths_json(urls, options).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(is_browser_challenge, module)?)?;
    module.add_function(wrap_pyfunction!(fetch_text_json, module)?)?;
    module.add_function(wrap_pyfunction!(summarize_paths_json, module)?)?;
    module.add_class::<NativeBatch>()?;
    module.add_class::<ClientState>()?;
    module.add_class::<HookSession>()?;
    module.add_function(wrap_pyfunction!(load_config_json, module)?)?;
    module.add_function(wrap_pyfunction!(config_options_json, module)?)?;
    module.add_function(wrap_pyfunction!(seed_search_json, module)?)?;
    module.add_function(wrap_pyfunction!(seed_domain_json, module)?)?;
    module.add_function(wrap_pyfunction!(start_batch, module)?)?;
    module.add_function(wrap_pyfunction!(start_deep, module)?)?;
    module.add_function(wrap_pyfunction!(start_smart, module)?)?;
    module.add_function(wrap_pyfunction!(crawl_url_json, module)?)?;
    module.add_function(wrap_pyfunction!(map_json, module)?)?;
    module.add_function(wrap_pyfunction!(normalize_url, module)?)?;
    module.add_function(wrap_pyfunction!(normalize_identity_url, module)?)?;
    module.add_function(wrap_pyfunction!(get_queryless_url, module)?)?;
    module.add_function(wrap_pyfunction!(is_crawlable_content_url, module)?)?;
    module.add_function(wrap_pyfunction!(generate_content_hash, module)?)?;
    module.add_function(wrap_pyfunction!(matches_url_path_filters, module)?)?;
    module.add_function(wrap_pyfunction!(is_url_within_crawl_scope, module)?)?;
    Ok(())
}

#[pyfunction]
fn start_deep(py: Python<'_>, root: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let options =
            serde_json::from_str(&options).map_err(|e| PyValueError::new_err(e.to_string()))?;
        let inner = bulkcrawl::batch::CrawlBatch::start_deep(root, options)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(NativeBatch {
            inner: std::sync::Arc::new(inner),
        })
    })
}

#[pyclass]
struct HookSession {
    inner: std::sync::Arc<bulkcrawl::hooks::HookSession>,
}
#[pymethods]
impl HookSession {
    #[new]
    fn new(names: Vec<String>) -> PyResult<Self> {
        Ok(Self {
            inner: bulkcrawl::hooks::HookSession::new(names)
                .map_err(|e| PyValueError::new_err(e.to_string()))?,
        })
    }
    fn next_json<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            inner
                .next_json()
                .await
                .map_err(|e| PyValueError::new_err(e.to_string()))
        })
    }
    fn command<'py>(
        &self,
        py: Python<'py>,
        id: String,
        input: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            inner
                .command(&id, &input)
                .await
                .map_err(|e| PyValueError::new_err(e.to_string()))
        })
    }
    fn complete(&self, id: String, payload: String) -> PyResult<()> {
        self.inner
            .complete(&id, &payload)
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }
    fn close(&self) {
        self.inner.close();
    }
    fn start_batch<'py>(
        &self,
        py: Python<'py>,
        urls: Vec<String>,
        options: String,
        concurrency: usize,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let opts =
                serde_json::from_str(&options).map_err(|e| PyValueError::new_err(e.to_string()))?;
            let batch =
                bulkcrawl::batch::CrawlBatch::start_hooked(urls, opts, concurrency, Some(inner))
                    .map_err(|e| PyValueError::new_err(e.to_string()))?;
            Ok(NativeBatch {
                inner: std::sync::Arc::new(batch),
            })
        })
    }
    fn start_smart<'py>(
        &self,
        py: Python<'py>,
        root: String,
        options: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let opts =
                serde_json::from_str(&options).map_err(|e| PyValueError::new_err(e.to_string()))?;
            let batch = bulkcrawl::batch::CrawlBatch::start_smart(root, opts, Some(inner))
                .map_err(|e| PyValueError::new_err(e.to_string()))?;
            Ok(NativeBatch {
                inner: std::sync::Arc::new(batch),
            })
        })
    }
    fn start_deep<'py>(
        &self,
        py: Python<'py>,
        root: String,
        options: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let opts =
                serde_json::from_str(&options).map_err(|e| PyValueError::new_err(e.to_string()))?;
            let batch = bulkcrawl::batch::CrawlBatch::start_deep_hooked(root, opts, inner)
                .map_err(|e| PyValueError::new_err(e.to_string()))?;
            Ok(NativeBatch {
                inner: std::sync::Arc::new(batch),
            })
        })
    }
}

#[pyfunction]
fn seed_search_json(py: Python<'_>, query: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        bulkcrawl::discovery::seed_search_json(query, options)
            .await
            .map_err(|e| PyValueError::new_err(e.to_string()))
    })
}

#[pyfunction]
fn load_config_json(input: String) -> PyResult<String> {
    bulkcrawl::config::load_json(&input).map_err(|e| PyValueError::new_err(format!("{e:#}")))
}
#[pyfunction]
fn config_options_json(config: String, options: String) -> PyResult<String> {
    bulkcrawl::config::defaults_json(&config, &options)
        .map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
fn seed_domain_json(py: Python<'_>, domain: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        bulkcrawl::discovery::seed_domain_json(domain, options)
            .await
            .map_err(|e| PyValueError::new_err(e.to_string()))
    })
}

#[pyclass]
struct ClientState {
    state: bulkcrawl::client::State,
}
#[pymethods]
impl ClientState {
    fn close_idle<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let id = self.state.id;
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            bulkcrawl::client::close_idle(id).await;
            Ok(())
        })
    }
    #[new]
    fn new() -> Self {
        Self {
            state: Default::default(),
        }
    }
    #[getter]
    fn id(&self) -> u64 {
        self.state.id
    }
}

#[pyfunction]
fn start_smart(py: Python<'_>, root: String, options: String) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let opts =
            serde_json::from_str(&options).map_err(|e| PyValueError::new_err(e.to_string()))?;
        let inner = bulkcrawl::batch::CrawlBatch::start_smart(root, opts, None)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(NativeBatch {
            inner: std::sync::Arc::new(inner),
        })
    })
}
