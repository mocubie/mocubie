//! AppKit enables commands according to the focused view's action listeners.
use super::*;
use macos::{
    AppHelp, CancelTask, PackageSettings, ParameterPresets, ReloadManifest, RunApp, ToggleConsole,
};

impl Form {
    fn accepts_commands(&self, w: &mut Window, cx: &mut App) -> bool {
        let desktop = cx.global::<Desktop>();
        !self.close_pending
            && !self.presets_open
            && self.browse_task.is_none()
            && !desktop.maintenance
            && !desktop.quitting
            && !w.has_active_dialog(cx)
    }

    pub(super) fn menu_actions(
        &self,
        frame: Div,
        missing: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.accepts_commands(w, cx) {
            return frame;
        }
        let frame = frame.when(self.can_reload_manifest(cx), |v| {
            v.on_action(command::<ReloadManifest>(cx, Self::reload))
        });
        if self.id == SETTINGS {
            return frame;
        }
        // Missing components can prevent providers from ever resolving. Run
        // must still reach the same installation prompt as the primary button.
        let can_run = self.can_continue(w, cx)
            && !self.checking_environment
            && !self.paths.pending()
            && (missing || !self.resolving())
            && self.retry_issue(cx).is_none();
        let can_cancel = self
            .cancel
            .as_ref()
            .is_some_and(|c| !c.load(Ordering::Acquire));
        frame
            .on_action(command::<ToggleConsole>(cx, Self::toggle_console))
            .when(can_run, |v| {
                v.on_action(command::<RunApp>(cx, |s, w, cx| {
                    // A delayed Run must never turn into Cancel, or vice versa.
                    if s.can_continue(w, cx) && !s.checking_environment {
                        s.confirm_run(false, w, cx);
                    }
                }))
            })
            .when(can_cancel, |v| {
                v.on_action(command::<CancelTask>(cx, |s, _, cx| s.cancel_task(cx)))
            })
            .when(self.is_app(), |v| {
                v.on_action(command::<ParameterPresets>(cx, |s, _, cx| {
                    s.presets_open = true;
                    cx.notify();
                }))
            })
            .when(has_settings(&self.pkg.manifest), |v| {
                v.on_action(command::<PackageSettings>(cx, |s, _, cx| {
                    s.open_package_settings(cx)
                }))
            })
            .when(has_app_help(&self.pkg.manifest, &self.id), |v| {
                v.on_action(command::<AppHelp>(cx, |s, _, cx| s.open_app_help(cx)))
            })
    }
}

// A modal can open before the next frame replaces the dispatch tree.
fn command<A: Action>(
    cx: &Context<Form>,
    run: fn(&mut Form, &mut Window, &mut Context<Form>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(move |s, _, w, cx| {
        if s.accepts_commands(w, cx) {
            run(s, w, cx);
        }
    })
}
