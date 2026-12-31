//! Inspect the development copy before submitting a run. This never starts
//! an interpreter, installs dependencies or creates a history entry.
use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Run,
    Prepare,
    Reload,
    RepairLocal,
}

fn next(env: &Value) -> Next {
    match env["status"].as_str() {
        Some("reload") => Next::Reload,
        Some("ready") => Next::Run,
        _ if env["mode"] == "local" => Next::RepairLocal,
        _ => Next::Prepare,
    }
}

impl Form {
    // A successful switch can change the choices provided by a script even
    // when its input fields did not change. Keep drafts tied to their manifest.
    pub(crate) fn environment_changed(pkg: &Package, cx: &mut App) {
        if pkg.development {
            crate::help::refresh(pkg, cx);
        }
        let sessions = cx.global::<Desktop>().sessions.clone();
        for session in sessions.iter().filter_map(WeakEntity::upgrade) {
            let form = session.read(cx);
            if form.id == SETTINGS
                || form.busy()
                || form.pkg.development != pkg.development
                || form.pkg.root != pkg.root
                || form.pkg.original() != pkg.original()
            {
                continue;
            }
            session.update(cx, |s, cx| {
                s.refresh_binding();
                for field in &mut s.fields {
                    for provider in [&mut field.provider, &mut field.derive]
                        .into_iter()
                        .flatten()
                    {
                        provider.refresh = true;
                    }
                }
                cx.notify();
            });
        }
    }

    pub(super) fn check_environment(
        &mut self,
        prepare: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.resolving() || !self.can_continue(w, cx) {
            return;
        }
        let store = self.store.clone();
        let pkg = self.pkg.clone();
        let snapshot = self.request(cx);
        self.checking_environment = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let state = smol::unblock(move || store.development_environment(&pkg)).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.checking_environment = false;
                cx.notify();
                // The user can keep editing the draft during a slow filesystem read.
                if !s.can_continue(w, cx) || s.resolving() || s.request(cx) != snapshot {
                    return;
                }
                let state = match state {
                    Ok(env) => env,
                    Err(err) => {
                        s.message = Some(FormNotice::Error(format!("{err:#}")));
                        return;
                    }
                };
                let action = next(&state);
                let (title, explanation, label) = match action {
                    Next::Run => return s.confirm_entry(prepare, w, cx),
                    Next::RepairLocal => {
                        s.message = Some(FormNotice::Error(t(
                            "The local environment is unavailable. Restore it or change environments in Manage."
                        ).into()));
                        return;
                    }
                    Next::Reload => (
                        t("Manifest changed"),
                        t("Reload this window and review the updated fields before running."),
                        t("Reload manifest"),
                    ),
                    Next::Prepare => (
                        t(if state["status"] == "missing" { "Environment missing" } else { "Dependencies changed" }),
                        t("Update the managed environment before running. Downloads may be required."),
                        t("Update and run"),
                    ),
                };
                let answer = dialog::prompt(title, explanation).confirm(w, cx, label, dialog::Primary);
                cx.spawn_in(w, async move |weak, cx| {
                    if answer.await {
                        let _ = weak.update_in(cx, |s, w, cx| {
                            if !s.can_continue(w, cx) || s.request(cx) != snapshot {
                                return;
                            }
                            if action == Next::Reload {
                                s.reload(w, cx);
                            } else {
                                // Maintain the entry's own confirmation even after
                                // the user approved dependency preparation.
                                s.confirm_entry(true, w, cx);
                            }
                        });
                    }
                }).detach();
            });
        }).detach();
    }

    pub(super) fn can_continue(&self, w: &mut Window, cx: &mut App) -> bool {
        let desktop = cx.global::<Desktop>();
        !self.busy()
            && self.reloading.is_none()
            && self.installing.is_none()
            && !self.close_pending
            && !desktop.maintenance
            && !desktop.quitting
            && self.pkg.locale() == desktop.locale
            && !w.has_active_dialog(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{Next, next};
    use serde_json::json;

    #[test]
    fn dependency_updates_are_never_proposed_for_local_environments() {
        for mode in ["managed", "local"] {
            assert_eq!(next(&json!({"mode":mode,"status":"ready"})), Next::Run);
            assert_eq!(next(&json!({"mode":mode,"status":"reload"})), Next::Reload);
            for status in ["changed", "missing"] {
                assert_eq!(
                    next(&json!({"mode":mode,"status":status})),
                    if mode == "local" {
                        Next::RepairLocal
                    } else {
                        Next::Prepare
                    }
                );
            }
        }
    }
}
