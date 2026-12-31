//! Explicit recovery from the exact ZIP recorded at installation. The old
//! manifest, interpreter path and package files are never executed or trusted.
use crate::{Package, Store, archive::Staged, local_id, state, storage::inspect_regular, string};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::ErrorKind, path::Path};

fn binding_for_repair(slot: &Path) -> Result<Option<Value>> {
    let runtime = slot.join("runtime.json");
    for (path, directory) in [(slot, true), (runtime.as_path(), false)] {
        if fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
            return Ok(None);
        }
        ensure!(
            inspect_regular(path)?.is_dir() == directory,
            "Invalid runtime location"
        );
    }
    // A lost or corrupt binding should not block recovery. Only the required
    // groups will be rebuilt, explicitly disclosed before confirmation.
    Ok(serde_json::from_slice(&fs::read(runtime)?).ok())
}

impl Store {
    pub fn preview_repair(&self, id: &str, zip: &Path) -> Result<Value> {
        local_id(id)?;
        let _storage = self.storage_lock(false)?;
        let archive = Staged::read(&self.temp, zip)?;
        let _lease = self.lease(id, false)?;
        self.repair_plan(id, &archive)
    }

    fn repair_plan(&self, id: &str, archive: &Staged) -> Result<Value> {
        let base = self.packages.join(id);
        let registration = base.join("current.json");
        ensure!(
            inspect_regular(&base)?.is_dir() && inspect_regular(&registration)?.is_file(),
            "Missing installation record"
        );
        let current = state::read(&registration)?;
        ensure!(
            archive.manifest["id"] == id
                && archive.manifest["version"] == current["version"]
                && archive.sha256 == current["sha256"],
            "Repair requires the original ZIP for {id}, version {}. Its SHA-256 must match the installation record",
            string(&current["version"])?
        );
        let slot = base.join(uuid::Uuid::parse_str(string(&current["slot"])?)?.to_string());
        let binding = binding_for_repair(&slot)?.unwrap_or_default();
        // Only carry selections across. Never execute an interpreter from a
        // damaged slot, even when its runtime version appears compatible.
        let saved = binding["groups"].as_array().filter(|groups| {
            groups.iter().all(|group| {
                group
                    .as_str()
                    .is_some_and(|id| archive.manifest["dependencies"].get(id).is_some())
            })
        });
        let groups = crate::object(&archive.manifest["dependencies"])
            .filter(|(key, spec)| {
                spec["optional"] != true
                    || saved.is_some_and(|groups| groups.iter().any(|id| id == *key))
            })
            .map(|(key, _)| key)
            .collect::<Vec<_>>();
        let identity = json!(["repair", id, current, binding, archive.sha256]);
        let token = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
        Ok(json!({
            "id": id, "version":current["version"], "sha256":archive.sha256,
            "groups":groups, "restoresGroupSelection":saved.is_some(), "previousSlotRetained":true,
            "previousSlot":current["slot"], "token":token
        }))
    }

    pub fn repair_checked(&self, id: &str, zip: &Path, token: &str) -> Result<Package> {
        local_id(id)?;
        self.operation("repair", Some(id), || {
            let _storage = self.storage_lock(false)?;
            let archive = Staged::installation(self, zip)?;
            let _lease = self.lease(id, true)?;
            let plan = self.repair_plan(id, &archive)?;
            ensure!(
                plan["token"] == token,
                "Installation changed. Review the repair again"
            );
            // Keep the previous slot intact: it can contain files unknown to
            // the original archive, or deliberate local changes.
            self.retain_repair_copy(id, string(&plan["previousSlot"])?)?;
            archive.publish(self, Some(&json!({"groups":plan["groups"]})))
        })
    }
}
