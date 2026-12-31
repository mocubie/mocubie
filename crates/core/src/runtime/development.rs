//! A local environment is borrowed. Its interpreter and dependencies are never
//! passed to the managed installer or to the generation retirement code.
use super::*;

fn default_python(root: &Path) -> PathBuf {
    root.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    })
}

fn local_paths(
    store: &Store,
    pkg: &Package,
    binding: &Value,
) -> Result<(PathBuf, Option<PathBuf>)> {
    ensure!(
        pkg.development && binding["mode"] == "local",
        "Expected a local development environment"
    );
    ensure!(
        binding["runtime"] == pkg.manifest["runtime"]["type"],
        "Runtime changed. Select a development environment again"
    );
    let python = binding["runtime"] == "python";
    let exe = PathBuf::from(string(&binding["interpreter"])?);
    ensure!(
        exe.is_absolute() && exe.is_file(),
        "Local interpreter is missing: {}",
        exe.display()
    );
    let modules = if python {
        if binding["pythonPath"].is_null() {
            ensure!(
                exe == default_python(&pkg.root) && pkg.root.join(".venv/pyvenv.cfg").is_file(),
                "Create .venv in the development folder or select a Python interpreter"
            );
        }
        None
    } else {
        let modules = pkg.root.join("node_modules");
        ensure!(
            modules.is_dir(),
            "Local node_modules is missing: {}",
            modules.display()
        );
        Some(modules)
    };
    // Check again on use, as a directory link may have changed since selection.
    let managed = dunce::canonicalize(&store.packages)?;
    for path in std::iter::once(&exe).chain(modules.iter()) {
        ensure!(
            !path.starts_with(&store.packages) && !dunce::canonicalize(path)?.starts_with(&managed),
            "A managed environment cannot be selected as a local dependency"
        );
    }
    Ok((exe, modules))
}

pub(super) fn local_environment(
    store: &Store,
    pkg: &Package,
    binding: &Value,
    lease: state::Lease,
) -> Result<Environment> {
    let (interpreter, node_modules) = local_paths(store, pkg, binding)?;
    version(&interpreter, &pkg.manifest["runtime"])?;
    Ok(Environment {
        interpreter,
        node_modules,
        local_dependencies: true,
        _lease: lease,
    })
}

impl Store {
    /// Inspect the loaded snapshot without launching the interpreter or an
    /// installer. A run still validates the actual version and architecture.
    pub fn development_environment(&self, pkg: &Package) -> Result<Value> {
        ensure!(pkg.development, "Expected a development folder");
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(&pkg.key(), false)?;
        let binding = self.binding(pkg)?;
        let local = binding["mode"] == "local";
        let status = if !pkg.matches_source()? {
            "reload"
        } else if local {
            if local_paths(self, pkg, &binding).is_ok() {
                "ready"
            } else {
                "missing"
            }
        } else if binding["hash"].is_null() {
            "missing"
        } else {
            let plan = Plan::new(pkg, &[], &binding)?;
            if binding["hash"] != plan.hash {
                "changed"
            } else if !binding["interpreter"]
                .as_str()
                .is_some_and(|path| Path::new(path).is_file())
                || (!plan.python
                    && !plan.files.is_empty()
                    && !binding["nodeModules"]
                        .as_str()
                        .is_some_and(|path| Path::new(path).is_dir()))
            {
                "missing"
            } else {
                "ready"
            }
        };
        Ok(json!({
            "mode": if local { "local" } else { "managed" }, "status":status,
            "interpreter":binding["interpreter"], "version":binding["version"],
            "pythonPath":binding["pythonPath"], "nodeModules":binding["nodeModules"],
            "groups":binding["groups"]
        }))
    }

    /// Verify the requested environment before changing the active selection.
    /// A failed switch leaves the previous mode and its files intact.
    pub fn set_development_environment(
        &self,
        pkg: &Package,
        local: bool,
        python: Option<&Path>,
    ) -> Result<()> {
        ensure!(pkg.development, "Expected a development folder");
        ensure!(
            python.is_none() || local && pkg.manifest["runtime"]["type"] == "python",
            "A custom Python interpreter requires local Python mode"
        );
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(&pkg.key(), true)?;
        ensure!(
            pkg.matches_source()?,
            "Manifest changed. Reload the package"
        );
        compatible_platform(&pkg.manifest)?;
        if !local {
            return self.update_managed(pkg, false);
        }
        let runtime = &pkg.manifest["runtime"];
        let is_python = runtime["type"] == "python";
        let interpreter = if is_python {
            // Keep the venv launcher path. Canonicalizing the final symlink on
            // Unix could silently run the global interpreter instead.
            python
                .map(PathBuf::from)
                .unwrap_or_else(|| default_python(&pkg.root))
        } else {
            detect(&pkg.root, "node", self.preferences()?["nodePath"].as_str())?
        };
        let modules = (!is_python).then(|| pkg.root.join("node_modules"));
        let mut record = json!({
            "mode":"local", "runtime":runtime["type"], "interpreter":interpreter,
            "pythonPath":python, "nodeModules":modules, "groups":[]
        });
        local_paths(self, pkg, &record)?;
        record["version"] = json!(version(&interpreter, runtime)?);
        ensure!(
            pkg.matches_source()?,
            "Manifest changed. Reload the package"
        );
        ensure!(
            !self
                .preparation
                .as_ref()
                .is_some_and(Preparation::cancelled),
            "Preparation cancelled"
        );
        self.save_development_binding(pkg, Some(record))
    }

    /// Refresh the managed selection, or discard a healthy generation only
    /// after its forced replacement has been built and verified.
    pub fn refresh_development(&self, pkg: &Package, force: bool) -> Result<()> {
        ensure!(pkg.development, "Expected a development folder");
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(&pkg.key(), true)?;
        ensure!(
            self.local_binding(pkg)?.is_none(),
            "Manage local dependencies in the development folder"
        );
        ensure!(
            pkg.matches_source()?,
            "Manifest changed. Reload the package"
        );
        compatible_platform(&pkg.manifest)?;
        self.update_managed(pkg, force)
    }

    fn update_managed(&self, pkg: &Package, force: bool) -> Result<()> {
        let record = self.managed_binding(pkg)?;
        let plan = Plan::new(pkg, &[], &record)?;
        if force || plan.ready(pkg, &record).is_err() {
            self.build(pkg, &plan, &record, Build::Run(None))?;
        }
        self.save_development_binding(pkg, None)
    }
}
