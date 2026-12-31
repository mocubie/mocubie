//! Transactional, explicit upgrades from local ZIPs. No code from the
//! candidate package is run during preview.
use crate::{Package, Store, archive::Staged, object, string};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::Path,
};

struct Upgrade {
    previous: Package,
    prior: Value,
    preview: Value,
}

fn newer(before: &str, after: &str) -> Result<()> {
    ensure!(
        Version::parse(after)?
            .cmp_precedence(&Version::parse(before)?)
            .is_gt(),
        "Upgrade requires a newer version. Installed {before}, selected {after}"
    );
    Ok(())
}

/// Required groups always follow the new manifest. When two formerly compatible
/// options now conflict, carry neither across and report both in the preview.
fn compatible_groups(
    current: &Value,
    target: &Value,
    binding: &Value,
) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let previous = binding["groups"]
        .as_array()
        .context("Missing installed dependency list")?
        .iter()
        .map(|id| string(id).map(str::to_owned))
        .collect::<Result<BTreeSet<_>>>()?;
    let same_runtime = current["runtime"]["type"] == target["runtime"]["type"];
    let deps = &target["dependencies"];
    let candidates = object(deps)
        .filter(|(id, group)| {
            group["optional"] != true
                || (same_runtime
                    && previous.contains(*id)
                    && current["dependencies"][id.as_str()]["optional"] == true)
        })
        .collect::<Vec<_>>();
    let mut counts = HashMap::new();
    for (_, group) in &candidates {
        if let Some(key) = group["exclusive"].as_str() {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    let groups = candidates
        .into_iter()
        .filter(|(_, group)| {
            group["optional"] != true
                || group["exclusive"]
                    .as_str()
                    .is_none_or(|key| counts[key] == 1)
        })
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    let removed = previous.difference(&groups).cloned().collect();
    Ok((groups, removed))
}

impl Store {
    /// Re-evaluate under the same lease that protects publishing. The token
    /// binds the active slot, environment, selections and ZIP contents.
    fn compare_upgrade(&self, archive: &Staged) -> Result<Upgrade> {
        let target = &archive.manifest;
        let id = string(&target["id"])?;
        let previous = self.get_registered(id).with_context(|| {
            format!("Cannot upgrade {id}. Select a ZIP for an installed package")
        })?;
        let old = &previous.manifest;
        newer(string(&old["version"])?, string(&target["version"])?)?;
        let binding = self.binding(&previous)?;
        let (groups, removed) = compatible_groups(old, target, &binding)?;
        let identity = json!([
            id,
            previous.root,
            old["version"],
            binding,
            archive.sha256,
            groups,
            removed
        ]);
        let token = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
        let mut preview = json!({
            "id":id, "from":old["version"], "to":target["version"],
            "groups":groups, "removedGroups":removed, "token":token, "sha256":archive.sha256
        });
        let selected = groups.iter().cloned().collect::<Vec<_>>();
        if let Some(bytes) = crate::download_estimate(target, &selected, true) {
            preview["estimatedDownloadBytes"] = json!(bytes);
        }
        let mut prior = if old["runtime"]["type"] == target["runtime"]["type"] {
            binding
        } else {
            json!({})
        };
        prior["groups"] = json!(groups);
        Ok(Upgrade {
            previous,
            prior,
            preview,
        })
    }

    pub fn preview_upgrade(&self, zip: &Path) -> Result<Value> {
        let _storage = self.storage_lock(false)?;
        let archive = Staged::read(&self.temp, zip)?;
        let _lease = self.lease(string(&archive.manifest["id"])?, false)?;
        Ok(self.compare_upgrade(&archive)?.preview)
    }

    pub fn upgrade(&self, zip: &Path) -> Result<Package> {
        self.operation("upgrade", None, || self.upgrade_local(zip, None))
    }

    pub fn upgrade_checked(&self, zip: &Path, token: &str) -> Result<Package> {
        self.operation("upgrade", None, || self.upgrade_local(zip, Some(token)))
    }

    fn upgrade_local(&self, zip: &Path, token: Option<&str>) -> Result<Package> {
        let _storage = self.storage_lock(false)?;
        let archive = Staged::installation(self, zip)?;
        crate::diagnostics::operation_phase("validated", Some(string(&archive.manifest["id"])?));
        let _lease = self.lease(string(&archive.manifest["id"])?, true)?;
        let Upgrade {
            previous,
            prior,
            preview,
        } = self.compare_upgrade(&archive)?;
        ensure!(
            token.is_none_or(|t| preview["token"] == t),
            "ZIP or active installation changed. Review the upgrade again"
        );
        let retired = previous.root.parent().context("Invalid installation")?;
        self.check_removal_references(&[retired.to_owned()])?;
        ensure!(
            !archive.source.starts_with(dunce::canonicalize(retired)?),
            "Move the ZIP outside the current installation before upgrading"
        );
        // Once activation succeeds, a file held by an external editor
        // must not turn a successful upgrade into an apparent rollback.
        crate::residue::replacing(
            self,
            retired,
            "retired-package",
            || archive.publish(self, Some(&prior)),
            |path| {
                let _ = fs::remove_dir_all(path);
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_semantic_precedence_ignores_build_metadata() {
        assert!(newer("1.0.0+old", "1.0.0+new").is_err());
        assert!(newer("1.0.0", "1.0.0-rc.3").is_err());
        assert!(newer("1.0.0-rc.2", "1.0.0-rc.10").is_ok());
        assert!(newer("1.0.0-rc.10", "1.0.0").is_ok());
        assert!(newer("1.9.0", "1.10.0").is_ok());
    }

    #[test]
    fn discard_missing_or_conflicting_choices_and_retain_compatible_ones() -> Result<()> {
        let before = json!({"runtime":{"type":"python"},"dependencies":{
            "gpu":{"optional":true},"cpu":{"optional":true},"extra":{"optional":true},
            "unsupported":{"optional":true},"removed":{"optional":true}}});
        let after = json!({"runtime":{"type":"python"},"dependencies":{
            "gpu":{"optional":true,"exclusive":"backend"},"cpu":{"optional":true,"exclusive":"backend"},
            "extra":{"optional":true},"unsupported":{"optional":true,"exclusive":"version"},
            "base":{"exclusive":"version"},"new":{"optional":true}}});
        let binding = json!({"groups":["gpu","cpu","extra","unsupported","removed"]});
        let (kept, dropped) = compatible_groups(&before, &after, &binding)?;
        assert_eq!(json!(kept), json!(["base", "extra"]));
        assert_eq!(
            json!(dropped),
            json!(["cpu", "gpu", "removed", "unsupported"])
        );
        Ok(())
    }
}
