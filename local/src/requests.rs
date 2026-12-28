//! Strict request bodies shared by the enabled server transports.
use crate::options::PageOptions;
#[cfg(feature = "mcp")]
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

#[derive(Deserialize)]
#[cfg_attr(feature = "mcp", derive(JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Scrape {
    pub url: String,
    #[serde(default)]
    pub options: PageOptions,
}
#[derive(Deserialize)]
#[cfg_attr(feature = "mcp", derive(JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Crawl {
    pub url: String,
    #[serde(default)]
    pub options: PageOptions,
    #[serde(default = "twenty")]
    pub max_pages: usize,
    #[serde(default = "two")]
    pub max_depth: u32,
}
fn twenty() -> usize {
    20
}
fn two() -> u32 {
    2
}
#[derive(Deserialize)]
#[cfg_attr(feature = "mcp", derive(JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Map {
    pub url: String,
    #[serde(default = "hundred")]
    pub limit: usize,
    pub search: Option<String>,
}
fn hundred() -> usize {
    100
}
