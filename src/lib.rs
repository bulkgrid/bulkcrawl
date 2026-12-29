//! Native web crawling, self-hosted REST and Bulkgrid Cloud.
//!
//! Both features are enabled by default. Select only `api` for a client
//! without the native crawler, or only `native` for in-process crawling.

#[cfg(feature = "api")]
pub mod api;
#[cfg(feature = "api")]
pub use api::{BulkcrawlCloud, SelfHosted};
#[cfg(feature = "api")]
mod sdk;
#[cfg(feature = "api")]
pub use sdk::BulkCrawl;

#[cfg(feature = "native")]
pub use bulkcrawl_core::network::Policy as NetworkPolicy;

#[cfg(feature = "native")]
include!("native.rs");
