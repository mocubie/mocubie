pub use app_environment::validate_app_environment;
pub use archive::{ImportedPackage, PackageDates, UnavailablePackage, pack, pack_preview};
pub use execution::{
    EnvironmentFailure, exit_code, failure, missing_groups, missing_groups_with,
    sensitive_environment_value, validate_request,
};
pub use language::{PackageLanguage, requested_locale};
pub use mocubie_manifest as manifest;
pub use queue::ExternalRun;
pub use runtime::preparation::{
    Phase as PreparationPhase, Preparation, Progress as PreparationProgress, download_estimate,
};
pub use runtime::{NODE_MIN_VERSION, PreparationNeeded};
pub use state::{Package, Store};
pub use storage::DevelopmentFolder;
pub use usage::Usage;

mod app_environment;
mod archive;
pub mod diagnostics;
mod execution;
pub mod help;
mod integrity;
mod language;
mod queue;
mod repair;
mod residue;
mod runtime;
mod scratch;
mod secret;
mod state;
mod storage;
mod upgrade;
mod usage;

use anyhow::{Result, anyhow, ensure};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn object(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn string(value: &Value) -> Result<&str> {
    value.as_str().ok_or_else(|| anyhow!("Expected a string"))
}

fn uid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Directories created exclusively by this invocation. Never wrap existing paths.
struct Scratch(PathBuf);
impl Scratch {
    fn new(parent: &Path) -> Result<Self> {
        fs::create_dir_all(parent)?;
        let path = parent.join(uid());
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    fn commit(mut self) {
        self.0.clear();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn local_id(id: &str) -> Result<()> {
    ensure!(
        id.split('.')
            .all(|part| part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
        "Invalid package ID"
    );
    Ok(())
}
