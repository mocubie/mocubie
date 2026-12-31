//! Manifest v1 loading, validation and field evaluation shared by every host.

/// Version of the API exposed to app entry points by this host.
pub const HOST_API_VERSION: &str = "0.1.0";

mod batch;
pub use batch::batch_input;
mod conditions;
mod fields;
pub mod help;
mod loader;
mod locale;
mod references;
mod version;

pub use conditions::{matches, matches_with, order, query_order};
pub use fields::{
    extensions, is_path_field, options, output_paths, validate_draft, validate_provider_options,
    validate_value,
};
pub use loader::{InvalidMetadata, load, load_localized, load_with_resources, load_with_warnings};
pub use locale::Localized;
pub use version::compatible;

use serde_json::Value;

fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn elements(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
