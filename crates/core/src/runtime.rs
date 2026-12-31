use crate::{Package, Scratch, Store, array, manifest, object, state, string};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};

mod development;
mod groups;
#[cfg(target_os = "macos")]
mod nvm;
pub(crate) mod preparation;
mod requirements;
use preparation::{Phase, Preparation};
pub(crate) use requirements::requirements_files;
#[cfg(test)]
mod tests;

pub const NODE_MIN_VERSION: semver::Version = semver::Version::new(22, 15, 0);

fn deep_venv(path: &Path) -> bool {
    // Reserve room for site-packages, wheel metadata and temp suffixes.
    cfg!(windows) && path.as_os_str().to_string_lossy().encode_utf16().count() + 86 >= 260
}

/// A missing binding can be repaired with explicit preparation. Other failures
/// (e.g. an installer error) keep their original diagnostics.
#[derive(Debug)]
pub struct PreparationNeeded(&'static str);

impl std::fmt::Display for PreparationNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}. Use --prepare", self.0)
    }
}
impl std::error::Error for PreparationNeeded {}

pub(crate) struct Environment {
    pub interpreter: PathBuf,
    pub node_modules: Option<PathBuf>,
    pub local_dependencies: bool,
    _lease: state::Lease,
}

pub(crate) fn compatible_platform(m: &Value) -> Result<()> {
    let arch = match env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        s => s,
    };
    ensure!(
        manifest::compatible(string(&m["hostApi"])?, manifest::HOST_API_VERSION)?,
        "Requires host API {}",
        m["hostApi"]
    );
    ensure!(
        m.get("platforms").is_none()
            || array(&m["platforms"]).any(|p| {
                p["os"] == env::consts::OS
                    && (p.get("arch").is_none() || array(&p["arch"]).any(|a| a == arch))
            }),
        "Package is incompatible with this platform"
    );
    Ok(())
}

fn executable(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: access only borrows this NUL-terminated path for the call.
        unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    true
}

fn detect(excluded: &Path, name: &str, configured: Option<&str>) -> Result<PathBuf> {
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b)),
        "Invalid program name"
    );
    let cwd = dunce::canonicalize(env::current_dir()?)?;
    let permitted = |path: &Path| {
        path.is_absolute()
            && is_executable(path)
            && !path.starts_with(excluded)
            && path.parent() != Some(cwd.as_path())
    };
    if let Some(path) = configured.filter(|s| !s.is_empty()) {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute() && is_executable(&path),
            "Configured {name} executable is missing or cannot be executed"
        );
        let resolved = dunce::canonicalize(&path).unwrap_or(path);
        ensure!(
            !resolved.starts_with(excluded),
            "Invalid program inside the package"
        );
        return Ok(resolved);
    }
    let mut dirs: Vec<PathBuf> =
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
    #[cfg(target_os = "macos")]
    if name == "node" {
        // Finder doesn't run a shell. Keep explicit settings and PATH ahead of nvm.
        dirs.extend(nvm::default_bin());
    }
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
    }
    #[cfg(windows)]
    {
        if let Some(local) = dirs::data_local_dir() {
            dirs.push(local.join("Microsoft/WinGet/Links"));
        }
        if let Some(programs) = env::var_os("ProgramFiles") {
            dirs.push(PathBuf::from(programs).join("nodejs"));
        }
    }
    #[cfg(unix)]
    dirs.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    for dir in dirs {
        let candidate = dir.join(executable(name));
        if !permitted(&candidate) {
            continue;
        }
        let resolved = dunce::canonicalize(&candidate).unwrap_or(candidate);
        if permitted(&resolved) {
            return Ok(resolved);
        }
    }
    bail!("Install {name} or configure its local path")
}

fn command(path: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(path);
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(windows))]
    Command::new(path)
}

fn invoke(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("Cannot start {}", Path::new(cmd.get_program()).display()))?;
    ensure!(
        out.status.success(),
        "{} failed: {}",
        Path::new(cmd.get_program()).display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn node_command(path: &Path) -> Command {
    let mut cmd = command(path);
    cmd.env_remove("NODE_OPTIONS").env_remove("NODE_PATH");
    cmd
}

fn check_node_version(output: &str) -> Result<()> {
    let version = semver::Version::parse(output.trim_start_matches('v'))
        .context("Invalid Node.js version")?;
    ensure!(
        version >= NODE_MIN_VERSION,
        "Found Node.js {output}, need Node.js {NODE_MIN_VERSION} or later"
    );
    // Synchronous module hooks landed in 23.5 before being backported to 22.15.
    ensure!(
        version.major != 23 || version.minor >= 5,
        "Node.js {output} lacks module.registerHooks. Use Node.js 23.5.0 or later on this release line"
    );
    Ok(())
}

fn check_architecture(arch: &str) -> Result<()> {
    let arch = match arch {
        "x64" | "amd64" => "x86_64",
        "arm64" => "aarch64",
        "ia32" | "i386" | "i686" | "win32" => "x86",
        arch => arch,
    };
    ensure!(
        arch == env::consts::ARCH,
        "Interpreter architecture {arch} does not match this host ({})",
        env::consts::ARCH
    );
    Ok(())
}

fn node_version(path: &Path) -> Result<String> {
    let output = invoke(node_command(path).args([
        "-p",
        "process.version + ' ' + process.arch + ' ' + typeof require('module').registerHooks",
    ]))?;
    let mut fields = output.split_whitespace();
    let version = fields.next().context("Missing Node.js version")?;
    check_node_version(version)?;
    check_architecture(fields.next().context("Missing Node.js architecture")?)?;
    ensure!(
        fields.next() == Some("function"),
        "Node.js lacks module.registerHooks"
    );
    Ok(version.into())
}

fn uv_version(path: &Path) -> Result<String> {
    let version = invoke(command(path).arg("--version"))?;
    ensure!(version.starts_with("uv "), "Expected a uv executable");
    let venv = invoke(command(path).args(["--no-config", "venv", "--help"]))?;
    let pip = invoke(command(path).args(["--no-config", "pip", "install", "--help"]))?;
    for (help, options) in [
        (venv, ["--managed-python", "--no-project", "--python"]),
        (pip, ["--requirements", "--link-mode", "--python"]),
    ] {
        for option in options {
            ensure!(
                help.split_whitespace().any(|word| word == option),
                "{version} does not support {option}. Update uv or select another executable"
            );
        }
    }
    Ok(version)
}

fn version(path: &Path, runtime: &Value) -> Result<String> {
    let req = string(&runtime["version"])?;
    let version = if runtime["type"] == "nodejs" {
        node_version(path)?
    } else {
        // Universal 2 reports the distribution's architectures through sysconfig.
        // On macOS check the running interpreter's slice instead.
        let probe = if cfg!(target_os = "macos") {
            "import sys, platform; print(sys.version.split()[0], platform.machine())"
        } else {
            "import sys, sysconfig; print(sys.version.split()[0], sysconfig.get_platform().split('-')[-1])"
        };
        let output = invoke(command(path).args(["-I", "-B", "-c", probe]))?;
        let (number, arch) = output
            .split_once(' ')
            .context("Invalid Python version or architecture")?;
        check_architecture(arch)?;
        number.into()
    };
    let semver = version
        .trim_start_matches("Python ")
        .trim_start_matches('v');
    ensure!(
        manifest::compatible(req, semver)?,
        "Found {version}, need {req}"
    );
    Ok(semver.to_owned())
}

enum Build<'a> {
    Import,
    Run(Option<&'a AtomicBool>),
    Migration(&'a AtomicBool),
}

impl Build<'_> {
    fn cancelled(&self) -> bool {
        match self {
            Self::Import | Self::Run(None) => false,
            Self::Run(Some(flag)) | Self::Migration(flag) => {
                flag.load(std::sync::atomic::Ordering::Acquire)
            }
        }
    }
}

struct Plan {
    python: bool,
    groups: BTreeSet<String>,
    files: Vec<PathBuf>,
    hash: String,
}

impl Plan {
    fn ready(&self, pkg: &Package, record: &Value) -> Result<(PathBuf, Option<PathBuf>)> {
        ensure!(
            record["hash"] == self.hash,
            PreparationNeeded("Environment or dependency group not ready")
        );
        let exe = PathBuf::from(string(&record["interpreter"])?);
        ensure!(
            exe.is_absolute() && exe.is_file(),
            PreparationNeeded("Bound interpreter missing")
        );
        let checked = version(&exe, &pkg.manifest["runtime"]);
        if self.python {
            checked.context(PreparationNeeded("Bound Python is incompatible"))?;
        } else {
            checked.context(PreparationNeeded("Bound Node.js is incompatible"))?;
        }
        let modules = record["nodeModules"].as_str().map(PathBuf::from);
        if !self.python && !self.files.is_empty() {
            ensure!(
                modules
                    .as_ref()
                    .is_some_and(|dir| dir.is_absolute() && dir.is_dir()),
                PreparationNeeded("Missing node_modules")
            );
        }
        Ok((exe, modules))
    }

    fn selected_groups(
        pkg: &Package,
        requested: &[String],
        record: &Value,
    ) -> Result<BTreeSet<String>> {
        let deps = &pkg.manifest["dependencies"];
        for id in requested {
            ensure!(deps.get(id).is_some(), "Unknown dependency group {id}");
        }
        let mut groups = BTreeSet::new();
        for (id, group) in object(deps) {
            if group["optional"] != true
                || requested.contains(id)
                || array(&record["groups"]).any(|g| g == id)
            {
                groups.insert(id.clone());
            }
        }
        let mut exclusive = HashMap::new();
        for id in &groups {
            let group = &deps[id];
            if let Some(key) = group["exclusive"].as_str()
                && let Some(other) = exclusive.insert(key, id)
            {
                bail!(
                    "Dependency groups {other} and {id} are mutually exclusive. Review and confirm the switch in package dependencies"
                );
            }
        }
        Ok(groups)
    }

    fn new(pkg: &Package, requested: &[String], record: &Value) -> Result<Self> {
        let m = &pkg.manifest;
        let python = m["runtime"]["type"] == "python";
        let groups = Self::selected_groups(pkg, requested, record)?;
        let mut files = Vec::new();
        for id in &groups {
            files.push(pkg.root.join(string(&m["dependencies"][id]["file"])?));
        }
        if m.get("dependencies").is_none() {
            let path = pkg.root.join(if python {
                "requirements.txt"
            } else {
                "package.json"
            });
            if path.is_file() {
                files.push(path);
            }
        }
        if !python && !files.is_empty() {
            let lock = pkg.root.join("package-lock.json");
            if lock.is_file() {
                files.push(lock);
            }
        }
        let mut hash = Sha256::new();
        hash.update(m["runtime"].to_string());
        hash.update(json!(groups).to_string());
        requirements::fingerprint(&pkg.root, &files, python, &mut hash)?;
        Ok(Self {
            python,
            groups,
            files,
            hash: format!("{:x}", hash.finalize()),
        })
    }
}

impl Store {
    pub fn local_uv_cache(&self) -> Result<PathBuf> {
        let uv = self.detected("uv")?;
        let path = PathBuf::from(invoke(command(&uv).args(["--no-config", "cache", "dir"]))?);
        ensure!(path.is_absolute(), "uv returned an invalid cache directory");
        Ok(path)
    }

    pub fn detected(&self, program: &str) -> Result<PathBuf> {
        self.program_version(program).map(|(path, _)| path)
    }
    pub fn program_version(&self, program: &str) -> Result<(PathBuf, String)> {
        ensure!(matches!(program, "uv" | "node"), "Unsupported host program");
        let preferences = self.preferences()?;
        let path = detect(
            &self.packages,
            program,
            preferences[format!("{program}Path")].as_str(),
        )?;
        let version = if program == "node" {
            node_version(&path)?
        } else {
            uv_version(&path)?
        };
        Ok((path, version))
    }
    fn environment_base(&self, pkg: &Package) -> PathBuf {
        if pkg.development {
            self.packages.join(".dev").join(pkg.key())
        } else {
            pkg.root.parent().unwrap().to_owned()
        }
    }

    pub fn binding(&self, pkg: &Package) -> Result<Value> {
        if let Some(binding) = self.local_binding(pkg)? {
            return Ok(binding);
        }
        self.managed_binding(pkg)
    }

    fn managed_binding(&self, pkg: &Package) -> Result<Value> {
        state::read(&self.environment_base(pkg).join("runtime.json"))
    }

    pub(crate) fn prepare_initial(&self, pkg: &Package) -> Result<()> {
        self.prepare_upgrade(pkg, &Value::Null)
    }

    // A pending import owns its slot across retries. The binding may already
    // have been published before final verification or activation failed.
    pub(crate) fn prepare_pending(&self, pkg: &Package, groups: &Value) -> Result<()> {
        compatible_platform(pkg.original())?;
        let requested = groups
            .as_array()
            .context("Invalid pending dependency groups")?
            .iter()
            .map(|id| string(id).map(str::to_owned))
            .collect::<Result<Vec<_>>>()?;
        let plan = Plan::new(pkg, &requested, &Value::Null)?;
        let base = self.environment_base(pkg);
        let binding = self.managed_binding(pkg)?;
        let mut old = Value::Null;
        if let Some(generation) = binding.get("generation") {
            let id = uuid::Uuid::parse_str(string(generation)?)?.to_string();
            let path = base.join(&id);
            if path.try_exists()? {
                crate::residue::check_generation(&path)?;
                self.check_removal_references(&[path])?;
                // Never inherit an executable path from an unpublished binding.
                old = json!({"generation":id});
            }
        }
        self.build(pkg, &plan, &old, Build::Import)
    }

    /// Create a binding in a fresh installation slot. The caller holds the
    /// package lease and publishes the slot only after preparation succeeds.
    pub(crate) fn prepare_upgrade(&self, pkg: &Package, prior: &Value) -> Result<()> {
        compatible_platform(&pkg.manifest)?;
        let requested = array(&prior["groups"])
            .map(|id| string(id).map(str::to_owned))
            .collect::<Result<Vec<_>>>()?;
        let plan = Plan::new(pkg, &requested, &Value::Null)?;
        // Never retire a previous generation in another slot.
        let interpreter = json!({
            "runtime":prior["runtime"], "version":prior["version"],
            "interpreter":prior["interpreter"]
        });
        self.build(pkg, &plan, &interpreter, Build::Run(None))
    }

    pub(crate) fn rebuild(&self, pkg: &Package, record: &Value, cancel: &AtomicBool) -> Result<()> {
        compatible_platform(&pkg.manifest)?;
        let plan = Plan::new(pkg, &[], record)?;
        self.build(pkg, &plan, record, Build::Migration(cancel))?;
        let next = self.binding(pkg)?;
        ensure!(
            next["hash"] == plan.hash
                && next["groups"] == json!(plan.groups)
                && next["groups"] == record["groups"],
            "Cannot verify the restored environment"
        );
        Ok(())
    }

    /// Hold a shared lease for the complete run, including any helper processes.
    /// Environment mutation and uninstall require an exclusive lease.
    pub(crate) fn environment(
        &self,
        pkg: &Package,
        requested: &[String],
        prepare: bool,
    ) -> Result<Environment> {
        self.environment_for_run(pkg, requested, prepare, None)
    }

    pub(crate) fn environment_for_run(
        &self,
        pkg: &Package,
        requested: &[String],
        prepare: bool,
        cancel: Option<&AtomicBool>,
    ) -> Result<Environment> {
        ensure!(
            pkg.development || pkg.root.starts_with(self.packages.join(pkg.id())),
            "Reopen this app from the current library"
        );
        compatible_platform(&pkg.manifest)?;
        let key = pkg.key();
        let check = || -> Result<(Value, Plan)> {
            self.ensure_current(pkg)?;
            ensure!(
                pkg.root.join("manifest.yaml").is_file(),
                "Package no longer installed"
            );
            let record = self.binding(pkg)?;
            ensure!(
                record["mode"] != "local",
                "Development environment changed. Try again"
            );
            let plan = Plan::new(pkg, requested, &record)?;
            Ok((record, plan))
        };
        let mut lease = self.lease(&key, false)?;
        if let Some(binding) = self.local_binding(pkg)? {
            ensure!(
                pkg.root.join("manifest.yaml").is_file(),
                "Development folder unavailable"
            );
            Plan::selected_groups(pkg, requested, &Value::Null)?;
            return development::local_environment(self, pkg, &binding, lease);
        }
        let (record, plan) = check()?;
        let (interpreter, node_modules) = match plan.ready(pkg, &record) {
            Ok(data) => data,
            Err(_) if prepare => {
                drop(lease);
                let exclusive = self.lease(&key, true)?;
                let (record, plan) = check()?;
                if plan.ready(pkg, &record).is_err() {
                    self.build(pkg, &plan, &record, Build::Run(cancel))?;
                }
                drop(exclusive);
                lease = self.lease(&key, false)?;
                let (record, plan) = check()?;
                plan.ready(pkg, &record)?
            }
            Err(err) => return Err(err),
        };
        Ok(Environment {
            interpreter,
            node_modules,
            local_dependencies: false,
            _lease: lease,
        })
    }

    pub fn prepare_group(&self, pkg: &Package, group: &str) -> Result<()> {
        self.prepare_groups(pkg, &[group.to_owned()])
    }

    /// Add the requested groups in one managed generation, without starting a
    /// run or replacing a mutually exclusive group selected by the user.
    pub fn prepare_groups(&self, pkg: &Package, groups: &[String]) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        ensure!(
            !self
                .preparation
                .as_ref()
                .is_some_and(Preparation::cancelled),
            "Preparation cancelled"
        );
        ensure!(
            self.local_binding(pkg)?.is_none(),
            "Manage local dependencies in the development folder"
        );
        ensure!(
            !pkg.development || pkg.matches_source()?,
            "Manifest changed. Reload the package before changing its dependencies"
        );
        let env = self.environment(pkg, groups, true)?;
        ensure!(
            !env.local_dependencies,
            "Development environment changed. Try again"
        );
        Ok(())
    }

    pub(crate) fn can_prepare(&self, pkg: &Package) -> bool {
        if !matches!(self.local_binding(pkg), Ok(None)) {
            return false;
        }
        let prefs = self.preferences().unwrap_or_default();
        if pkg.manifest["runtime"]["type"] == "python" {
            detect(&pkg.root, "uv", prefs["uvPath"].as_str())
                .is_ok_and(|uv| uv_version(&uv).is_ok())
        } else {
            detect(&pkg.root, "node", prefs["nodePath"].as_str()).is_ok_and(|node| {
                version(&node, &pkg.manifest["runtime"]).is_ok()
                    && (!pkg.root.join("package.json").exists() || npm_cli(&node).is_ok())
            })
        }
    }

    fn build(&self, pkg: &Package, plan: &Plan, old: &Value, mode: Build<'_>) -> Result<()> {
        let result = self.operation("prepare", Some(pkg.id()), || {
            self.build_generation(pkg, plan, old, mode)
        });
        if result.is_err() && pkg.development {
            // A failed first build must not leave an empty, unowned directory
            // that blocks subsequent cleanup of a local-only selection.
            let _ = fs::remove_dir(self.environment_base(pkg));
        }
        result
    }

    fn build_generation(
        &self,
        pkg: &Package,
        plan: &Plan,
        old: &Value,
        mode: Build<'_>,
    ) -> Result<()> {
        let local = Preparation::default();
        let progress = self.preparation.as_ref().unwrap_or(&local);
        let cancelled = || mode.cancelled() || progress.cancelled();
        let stage = |phase| -> Result<()> {
            ensure!(!cancelled(), "Preparation cancelled");
            progress.update(phase, "");
            Ok(())
        };
        let install = |cmd: &mut Command| {
            mocubie_runner::run_installer(cmd, cancelled, |line| {
                progress.observe(line);
            })
        };
        stage(Phase::Checking)?;
        let base = self.environment_base(pkg);
        // A fresh installation is already tracked as one complete slot.
        let tracked = !matches!(mode, Build::Migration(_))
            && (matches!(mode, Build::Import) || pkg.development || old["generation"].is_string());
        let staging = crate::residue::Work::new(&base, tracked.then_some((self, "environment")))?;
        let prefs = self.preferences()?;
        let runtime = &pkg.manifest["runtime"];
        let mut modules = None;
        let exe = if plan.python {
            let range = string(&runtime["version"])?;
            let uv = detect(&pkg.root, "uv", prefs["uvPath"].as_str())?;
            uv_version(&uv)?;
            stage(Phase::Python)?;
            progress.log("uv venv --managed-python");
            let target = staging.0.join(".venv");
            // uv persists wheel metadata and console launchers via temporary
            // names. On Windows these can exceed MAX_PATH well before Python
            // itself reaches the limit. Keep room for site-packages and the
            // wheel's metadata, then move only a relocatable venv.
            let short = if !plan.files.is_empty()
                && deep_venv(&target)
                && invoke(command(&uv).args(["--no-config", "venv", "--help"]))?
                    .split_whitespace()
                    .any(|s| s == "--relocatable")
            {
                let parent = self.packages.join(".staging");
                fs::create_dir_all(&parent)?;
                ensure!(
                    crate::storage::inspect_regular(&self.packages)?.is_dir()
                        && crate::storage::inspect_regular(&parent)?.is_dir(),
                    "Invalid staging location"
                );
                crate::diagnostics::operation_phase("short-path staging", None);
                let claim =
                    (!matches!(mode, Build::Migration(_))).then_some((self, "python-stage"));
                Some(crate::residue::Work::new(&parent, claim)?)
            } else {
                None
            };
            let working = short.as_ref().map_or(&staging.0, |work| &work.0);
            let venv = working.join(".venv");
            let mut uv_request = range.split_whitespace().collect::<Vec<_>>().join(",");
            if let Some(caret) = range.strip_prefix('^') {
                let major = caret.split('.').next().unwrap().parse::<u64>()?;
                uv_request = format!(">={caret},<{}", major.saturating_add(1));
            }
            if old["runtime"] == "python"
                && let Some(bound) = old["version"].as_str()
                && manifest::compatible(range, bound)?
                && (matches!(mode, Build::Migration(_))
                    || old["interpreter"]
                        .as_str()
                        .is_some_and(|p| Path::new(p).is_file()))
            {
                uv_request = bound.to_owned();
            }
            let uv_cmd = || {
                let mut cmd = command(&uv);
                cmd.current_dir(working)
                    .env("UV_CACHE_DIR", &self.uv_cache)
                    .env_remove("VIRTUAL_ENV")
                    .env_remove("CONDA_PREFIX")
                    .arg("--no-config");
                cmd
            };
            let mut create = uv_cmd();
            create.args([
                "venv",
                "--no-project",
                "--managed-python",
                "--python",
                &uv_request,
            ]);
            if short.is_some() {
                create.arg("--relocatable");
            }
            install(create.arg(&venv))
                .with_context(|| format!("uv could not prepare Python {range}"))?;
            let launcher = if cfg!(windows) {
                "Scripts/python.exe"
            } else {
                "bin/python"
            };
            let python = venv.join(launcher);
            if !plan.files.is_empty() {
                stage(Phase::Dependencies)?;
                version(&python, runtime)?;
                let mut pip = uv_cmd();
                pip.args(["pip", "install", "--python"]).arg(&python);
                if cfg!(windows) {
                    let link_mode = if self.probe_hardlinks()? {
                        "hardlink"
                    } else {
                        "copy"
                    };
                    pip.args(["--link-mode", link_mode]);
                }
                for file in &plan.files {
                    pip.arg("-r").arg(file);
                }
                progress.log("uv pip install");
                install(&mut pip).map_err(|e| {
                    let message = e.to_string();
                    if cfg!(windows) && message.contains("persist temporary file")
                        && (message.contains("os error 3") || message.contains("os error 206")) {
                        e.context("Windows could not save Python dependencies. Choose a shorter package storage path or update uv")
                    } else { e }
                })?;
            }
            if short.is_some() {
                fs::rename(venv, &target)
                    .context("Cannot publish the staged Python environment")?;
            }
            target.join(launcher)
        } else {
            let node = if let Some(bound) = old["interpreter"]
                .as_str()
                .filter(|_| old["runtime"] == "nodejs")
            {
                let bound = PathBuf::from(bound);
                if bound.is_file() && version(&bound, runtime).is_ok() {
                    bound
                } else {
                    detect(&pkg.root, "node", prefs["nodePath"].as_str())?
                }
            } else {
                detect(&pkg.root, "node", prefs["nodePath"].as_str())?
            };
            version(&node, runtime)?;
            if let Some(file) = plan.files.first() {
                stage(Phase::Dependencies)?;
                let npm = npm_cli(&node)?;
                fs::copy(file, staging.0.join("package.json"))?;
                let action = if let Some(lock) = plan.files.get(1) {
                    fs::copy(lock, staging.0.join("package-lock.json"))?;
                    "ci"
                } else {
                    "install"
                };
                let path = env::join_paths(
                    std::iter::once(node.parent().unwrap().to_path_buf())
                        .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
                )?;
                progress.log(&format!("npm {action}"));
                install(
                    node_command(&node)
                        .arg(npm)
                        .args([action, "--no-fund", "--no-audit"])
                        .current_dir(&staging.0)
                        .env("PATH", path)
                        .env("npm_config_loglevel", "http")
                        .env("npm_config_cache", &self.npm_cache),
                )?;
                let folder = staging.0.join("node_modules");
                fs::create_dir_all(&folder)?;
                modules = Some(folder);
            }
            node
        };
        stage(Phase::Verifying)?;
        let version = version(&exe, runtime)?;
        progress.log(&format!("Verified {} {version}", string(&runtime["type"])?));
        // An editable package may have changed during a long installation.
        // Discard the candidate instead of publishing an obsolete binding.
        let checked = Plan::new(pkg, &[], &json!({"groups":plan.groups}))?;
        ensure!(
            checked.hash == plan.hash && pkg.matches_source()?,
            "Package changed during preparation. Reload the package and try again"
        );
        ensure!(!cancelled(), "Preparation cancelled");
        let record = json!({"runtime":pkg.manifest["runtime"]["type"],"version":version,"interpreter":exe,
            "nodeModules":modules,"hash":plan.hash,"groups":plan.groups,"arch":env::consts::ARCH,
            "generation":staging.0.file_name().unwrap().to_str()});
        let publish = || {
            state::write(&base.join("runtime.json"), &record)?;
            staging.commit();
            Ok(())
        };
        if !matches!(mode, Build::Migration(_))
            && let Some(previous) = old["generation"]
                .as_str()
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
        {
            return crate::residue::replacing(
                self,
                &base.join(previous.to_string()),
                "retired-environment",
                publish,
                retire_generation,
            );
        }
        publish()
    }

    pub fn supports_hardlinks(&self) -> Result<bool> {
        let _storage = self.storage_lock(false)?;
        self.probe_hardlinks()
    }

    fn probe_hardlinks(&self) -> Result<bool> {
        let source = Scratch::new(&self.uv_cache)?;
        let dest = Scratch::new(&self.packages)?;
        let probe = source.0.join("probe");
        fs::write(&probe, b"probe")?;
        Ok(fs::hard_link(probe, dest.0.join("link")).is_ok())
    }
}

/// The replacement is already published and the exclusive lease is still
/// held. Windows can briefly keep an exited interpreter's image mapped.
/// Retry only this known, previously bound generation, never other siblings.
fn retire_generation(path: &Path) {
    #[cfg(windows)]
    for delay in [20, 50, 100, 200] {
        use windows_sys::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
        };
        match fs::remove_dir_all(path) {
            Err(e)
                if matches!(
                    e.raw_os_error().map(|code| code as u32),
                    Some(
                        ERROR_ACCESS_DENIED
                            | ERROR_DIR_NOT_EMPTY
                            | ERROR_LOCK_VIOLATION
                            | ERROR_SHARING_VIOLATION
                    )
                ) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            _ => return,
        }
    }
    let _ = fs::remove_dir_all(path);
}

fn npm_cli(node: &Path) -> Result<PathBuf> {
    let dir = node.parent().context("Invalid Node.js path")?;
    [
        "node_modules/npm/bin/npm-cli.js",
        "../lib/node_modules/npm/bin/npm-cli.js",
        "../share/nodejs/npm/bin/npm-cli.js",
    ]
    .iter()
    .map(|path| dir.join(path))
    .find(|file| file.is_file())
    .context("Install npm alongside Node.js")
}

pub(crate) fn programs(pkg: &Package, id: &str, settings: &Value) -> Result<Value> {
    let entry = pkg.entry(id)?;
    let mut result = json!({});
    for name in array(&entry["usesPrograms"]) {
        let name = string(name)?;
        let spec = &pkg.manifest["programs"][name];
        let explicit = spec["setting"]
            .as_str()
            .and_then(|id| settings[id].as_str());
        let sibling = spec["siblingOf"].as_str().and_then(|other| {
            let config = &pkg.manifest["programs"][other];
            let other_path = config["setting"]
                .as_str()
                .and_then(|id| settings[id].as_str());
            let program = detect(&pkg.root, other, other_path).ok()?;
            let path = program.parent()?.join(executable(name));
            is_executable(&path).then_some(path)
        });
        let path = if let (None, Some(path)) = (explicit, sibling) {
            Ok(path)
        } else {
            detect(&pkg.root, name, explicit)
        };
        match path {
            Ok(path) => result[name] = json!(path),
            Err(_) if spec["optional"] == true => (),
            Err(e) => return Err(crate::execution::program_failure(pkg, id, name, e)),
        }
    }
    Ok(result)
}
