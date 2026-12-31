//! Resolve nvm's default from disk without sourcing a user's shell configuration.
use semver::{Version, VersionReq};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub(super) fn default_bin() -> Option<PathBuf> {
    let root = env::var_os("NVM_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| dirs::home_dir().map(|home| home.join(".nvm")))?;
    resolve(&root)
}

fn default_version(root: &Path) -> Option<VersionReq> {
    // nvm can store "lts/*" -> "lts/jod" -> "v22.23.5". Only follow
    // simple alias names, and bound the chain in case of a cycle.
    let mut alias = String::from("default");
    for _ in 0..8 {
        let name = alias.strip_prefix("lts/").unwrap_or(&alias);
        if alias != "lts/*"
            && (name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return None;
        }
        alias = fs::read_to_string(root.join("alias").join(alias))
            .ok()?
            .trim()
            .to_owned();
        if matches!(alias.as_str(), "node" | "stable") {
            return Some(VersionReq::STAR);
        }
        let number = alias.strip_prefix('v').unwrap_or(&alias);
        if number.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            return VersionReq::parse(&format!("={number}")).ok();
        }
    }
    None
}

fn resolve(root: &Path) -> Option<PathBuf> {
    let requirement = default_version(root)?;
    fs::read_dir(root.join("versions/node"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = Version::parse(entry.file_name().to_str()?.strip_prefix('v')?).ok()?;
            let bin = entry.path().join("bin");
            (requirement.matches(&version) && bin.join("node").is_file()).then_some((version, bin))
        })
        .max()
        .map(|(_, bin)| bin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_installed_versions_and_bounds_aliases() -> anyhow::Result<()> {
        let dir = crate::Scratch::new(&env::temp_dir())?;
        let bin = |version: &str| dir.0.join("versions/node").join(version).join("bin");
        for version in ["v22.2.0", "v22.23.0", "v24.0.0"] {
            fs::create_dir_all(bin(version))?;
            fs::write(bin(version).join("node"), "")?;
        }
        let aliases = dir.0.join("alias");
        let default = aliases.join("default");
        fs::create_dir_all(aliases.join("lts"))?;
        fs::write(&default, "22\n")?;
        assert_eq!(resolve(&dir.0), Some(bin("v22.23.0")));
        fs::write(&default, "lts/*")?;
        fs::write(aliases.join("lts/*"), "lts/jod")?;
        fs::write(aliases.join("lts/jod"), "v22.2")?;
        assert_eq!(resolve(&dir.0), Some(bin("v22.2.0")));
        for invalid in ["default", "../other", "2", "system", ""] {
            fs::write(&default, invalid)?;
            assert_eq!(resolve(&dir.0), None);
        }
        Ok(())
    }
}
