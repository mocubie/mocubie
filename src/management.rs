use super::{Output, Store};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn development(store: Store, args: &[&String], out: &Output) -> Result<()> {
    let (path, flags) = args
        .split_first()
        .context("Expected a development directory")?;
    let path = Path::new(path);
    let api = super::preparing(store.clone());
    if flags.is_empty() {
        let prepared = api.dev(path).context("unavailable")?;
        return super::launch(store, Some((prepared, String::new(), json!({}))));
    }
    let pkg = api.open_development(path).context("unavailable")?;
    let flags: Vec<_> = flags.iter().map(|flag| flag.as_str()).collect();
    let open = match flags.as_slice() {
        ["--status"] => false,
        ["--update" | "--rebuild"] => {
            api.refresh_development(&pkg, flags[0] == "--rebuild")
                .context("unavailable")?;
            false
        }
        ["--managed"] | ["--local"] | ["--local", "--python", _] => {
            let python = flags.get(2).map(std::path::absolute).transpose()?;
            api.set_development_environment(&pkg, flags[0] == "--local", python.as_deref())
                .context("unavailable")?;
            !out.json && cfg!(feature = "desktop")
        }
        _ => bail!("Expected --status, --update, --rebuild, --managed or --local [--python EXE]"),
    };
    if open {
        super::launch(store, Some((pkg, String::new(), json!({}))))?;
    } else {
        out.show(&api.development_environment(&pkg).context("unavailable")?);
    }
    Ok(())
}

pub(super) fn execute(store: &Store, cmd: &str, args: &[&String], out: &Output) -> Result<()> {
    let (first, flags) = args
        .split_first()
        .context("Expected a package ID or local ZIP")?;
    match cmd {
        "cleanup" => {
            let report = match (first.as_str(), flags) {
                ("--preview", []) => store.preview_package_cleanup(),
                ("--confirm", [token]) => store.clean_packages_checked(token),
                _ => bail!("Expected cleanup --preview | --confirm TOKEN"),
            }
            .context("unavailable")?;
            out.show(&report);
        }
        "repair" => {
            let pkg = match flags {
                [zip, flag] if *flag == "--preview" => {
                    out.show(
                        &store
                            .preview_repair(first, Path::new(zip))
                            .context("unavailable")?,
                    );
                    return Ok(());
                }
                [zip, flag, token] if *flag == "--confirm" => {
                    store.repair_checked(first, Path::new(zip), token)
                }
                _ => bail!("Expected repair PACKAGE ZIP --preview | --confirm TOKEN"),
            }
            .context("unavailable")?;
            out.show(
                &json!({"packageId":pkg.id(),"version":pkg.manifest["version"],
                "repaired":true, "previousSlotRetained":true}),
            );
        }
        "install" => {
            let mut groups = vec![];
            for pair in flags.chunks(2) {
                ensure!(
                    pair.len() == 2 && pair[0] == "--group",
                    "Expected --group ID"
                );
                groups.push(pair[1].clone());
            }
            let pkg = store
                .install_groups(Path::new(first), &groups)
                .context("unavailable")?;
            out.show(
                &json!({"packageId":pkg.id(),"version":pkg.manifest["version"],"installed":true}),
            );
        }
        "upgrade" => {
            let zip = Path::new(first);
            let pkg = match flags {
                [] => store.upgrade(zip),
                [flag, token] if *flag == "--confirm" => store.upgrade_checked(zip, token),
                [flag] if *flag == "--preview" => {
                    out.show(&store.preview_upgrade(zip).context("unavailable")?);
                    return Ok(());
                }
                _ => bail!("Expected upgrade ZIP [--preview | --confirm TOKEN]"),
            }
            .context("unavailable")?;
            out.show(
                &json!({"packageId":pkg.id(),"version":pkg.manifest["version"],"upgraded":true}),
            );
        }
        "groups" => {
            let pkg = store.get(first).context("unavailable")?;
            if flags.is_empty() {
                let record = store.binding(&pkg).context("unavailable")?;
                let current = record["groups"].as_array().cloned().unwrap_or_default();
                let groups = pkg.manifest["dependencies"].as_object().into_iter().flatten()
                    .map(|(id, spec)| json!({
                        "id":id, "name":spec["name"], "optional":spec["optional"] == true,
                        "exclusive":spec["exclusive"], "installed":current.iter().any(|v| v == id)
                    })).collect::<Vec<_>>();
                out.show(&json!({"packageId":pkg.id(),"version":pkg.manifest["version"],"groups":groups}));
                return Ok(());
            }
            let [action, group, options @ ..] = flags else {
                bail!("Expected enable|disable GROUP")
            };
            let enable = match action.as_str() {
                "enable" => true,
                "disable" => false,
                _ => bail!("Expected enable|disable GROUP"),
            };
            let mut preview = false;
            let mut switch = false;
            let mut reviewed = None;
            let mut flags = options.iter();
            while let Some(flag) = flags.next() {
                match flag.as_str() {
                    "--preview" if !preview => preview = true,
                    "--confirm" if reviewed.is_none() => {
                        reviewed = Some(flags.next().context("Missing plan token")?.as_str());
                    }
                    "--switch" if enable && !switch => switch = true,
                    _ => bail!("Unexpected argument {flag}"),
                }
            }
            ensure!(
                !(preview && (switch || reviewed.is_some())),
                "Use --preview without --confirm or --switch"
            );
            let plan = store
                .group_plan(&pkg, group, enable)
                .context("unavailable")?;
            if !preview {
                if !switch && plan["conflicts"].as_array().is_some_and(|v| !v.is_empty()) {
                    bail!(
                        "This replaces {} and may affect apps {} or commands {}. Review with --preview and confirm with --switch",
                        plan["removes"],
                        plan["affectedApps"],
                        plan["affectedCommands"]
                    );
                }
                let token = reviewed
                    .or_else(|| plan["token"].as_str())
                    .context("Missing plan token")?;
                store
                    .apply_group(&pkg, group, enable, token, switch)
                    .context("unavailable")?;
            }
            let mut report = plan;
            report["applied"] = Value::Bool(!preview);
            out.show(&report);
        }
        _ => unreachable!(),
    }
    Ok(())
}
