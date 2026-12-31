use super::*;

/// Entries whose requirements may no longer be met after removing groups.
/// Conditional requirements count too, even if a particular run does not use them.
fn affected<'a>(entries: &'a Value, removed: &BTreeSet<&String>) -> Vec<&'a String> {
    object(entries)
        .filter(|(_, entry)| {
            array(&entry["requires"]).any(|req| {
                req.get("group")
                    .unwrap_or(req)
                    .as_str()
                    .is_some_and(|id| removed.iter().any(|name| name.as_str() == id))
            })
        })
        .map(|(id, _)| id)
        .collect()
}

impl Store {
    /// Produce a preview under a shared lease. No installers are run.
    pub fn group_plan(&self, pkg: &Package, group: &str, enable: bool) -> Result<Value> {
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(&pkg.key(), false)?;
        let (preview, _, _) = self.plan_change(pkg, group, enable)?;
        Ok(preview)
    }

    /// Commit only the specific change that was reviewed. Never perform a
    /// mutually exclusive switch through ordinary, implicit preparation.
    pub fn apply_group(
        &self,
        pkg: &Package,
        group: &str,
        enable: bool,
        token: &str,
        confirmed: bool,
    ) -> Result<()> {
        self.operation("group", Some(pkg.id()), || {
            let _storage = self.storage_lock(false)?;
            let _lease = self.lease(&pkg.key(), true)?;
            let (preview, plan, record) = self.plan_change(pkg, group, enable)?;
            ensure!(
                preview["token"] == token,
                "Dependency plan changed. Review the new plan before continuing"
            );
            ensure!(
                confirmed || array(&preview["conflicts"]).next().is_none(),
                "Switching mutually exclusive dependency groups requires explicit confirmation"
            );
            if record["groups"] == json!(plan.groups) && plan.ready(pkg, &record).is_ok() {
                return Ok(());
            }
            self.build(pkg, &plan, &record, super::Build::Run(None))
        })
    }

    fn plan_change(
        &self,
        pkg: &Package,
        group: &str,
        enable: bool,
    ) -> Result<(Value, Plan, Value)> {
        self.ensure_current(pkg)?;
        ensure!(
            self.local_binding(pkg)?.is_none(),
            "Manage local dependencies in the development folder"
        );
        ensure!(
            pkg.matches_source()?,
            "Manifest changed. Reload the package before changing its dependencies"
        );
        compatible_platform(&pkg.manifest)?;
        let manifest = &pkg.manifest;
        let deps = &manifest["dependencies"];
        let spec = deps
            .get(group)
            .with_context(|| format!("Unknown dependency group {group}"))?;
        ensure!(
            enable || spec["optional"] == true,
            "Cannot disable required dependency group {group}"
        );
        let record = self.binding(pkg)?;
        let current = array(&record["groups"])
            .map(|item| string(item).map(str::to_owned))
            .collect::<Result<BTreeSet<_>>>()?;
        let mut requested = current.clone();
        let mut conflicts = BTreeSet::new();
        if enable {
            if let Some(key) = spec["exclusive"].as_str() {
                for other in &current {
                    if other != group && deps[other]["exclusive"] == key {
                        ensure!(
                            deps[other]["optional"] == true,
                            "Group {group} conflicts with required dependency group {other}"
                        );
                        requested.remove(other);
                        conflicts.insert(other);
                    }
                }
            }
            requested.insert(group.to_owned());
        } else {
            requested.remove(group);
        }
        let plan = Plan::new(
            pkg,
            &requested.into_iter().collect::<Vec<_>>(),
            &Value::Null,
        )?;
        let adds: Vec<_> = plan.groups.difference(&current).cloned().collect();
        let removes: BTreeSet<_> = current.difference(&plan.groups).collect();
        // Tie confirmation to this installation, its current generation, the
        // requested operation and every selected requirements file's content.
        let identity = json!([pkg.root, pkg.original(), record, group, enable, plan.hash]);
        let token = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
        let mut preview = json!({
            "packageId": pkg.id(), "version": manifest["version"],
            "group":group, "enable":enable,
            "current":current, "target":plan.groups, "adds":adds, "removes":removes,
            "conflicts":conflicts, "token":token,
            "affectedApps":affected(&manifest["apps"], &removes),
            "affectedCommands":affected(&manifest["settings"]["commands"], &removes)
        });
        if let Some(bytes) = crate::download_estimate(manifest, &adds, false) {
            preview["estimatedDownloadBytes"] = json!(bytes);
        }
        Ok((preview, plan, record))
    }
}
