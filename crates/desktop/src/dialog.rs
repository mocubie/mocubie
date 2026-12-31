//! All decisions live in the originating window. Only explicitly activated
//! actions produce a choice. Escape, dismissal and window teardown cancel it.
use super::*;
pub(super) use ButtonVariant::{Danger, Primary};
use component::{
    button::ButtonVariant,
    dialog::{Dialog, DialogEntrance, DialogFooter},
};

pub(super) struct Prompt {
    title: SharedString,
    detail: SharedString,
}

pub(super) fn prompt(title: &str, detail: &str) -> Prompt {
    Prompt {
        title: title.to_owned().into(),
        detail: detail.to_owned().into(),
    }
}

pub(super) fn details(w: &mut Window, cx: &mut App, body: &str) {
    drop(prompt(t("Details"), body).ask(w, cx, t("Close"), &[]));
}

pub(super) struct Reply<T>(smol::channel::Sender<T>);

impl<T: Copy + 'static> Reply<T> {
    pub(super) fn button(&self, index: usize, value: T) -> Button {
        let reply = self.0.clone();
        Button::new(("answer", index))
            .h(px(34.))
            .px_4()
            .on_click(move |_, w, cx| {
                if reply.try_send(value).is_ok() {
                    reply.close();
                    w.close_dialog(cx);
                }
            })
    }
}

impl Prompt {
    pub(super) fn confirm(
        self,
        w: &mut Window,
        cx: &mut App,
        action: &str,
        variant: ButtonVariant,
    ) -> impl Future<Output = bool> + use<> {
        let answer = self.ask(w, cx, t("Cancel"), &[(action, variant)]);
        async move { answer.await == Some(0) }
    }

    /// Answers are indexed in declaration order. The first action goes on the
    /// right. Plain choices (such as drop targets) belong in the scrollable body.
    pub(super) fn ask(
        self,
        w: &mut Window,
        cx: &mut App,
        dismiss: &str,
        actions: &[(&str, ButtonVariant)],
    ) -> impl Future<Output = Option<usize>> + use<> {
        let actions = actions
            .iter()
            .map(|(label, variant)| (SharedString::from((*label).to_owned()), *variant))
            .collect::<Vec<_>>();
        self.choose(w, cx, dismiss, move |dialog, footer, reply, _| {
            let mut choices = Vec::new();
            let mut buttons = Vec::new();
            for (index, (label, variant)) in actions.iter().enumerate() {
                let button = reply
                    .button(index, index)
                    .with_variant(*variant)
                    .label(label.clone());
                if *variant == ButtonVariant::Default {
                    choices.push(button.w_full().tooltip(label.clone()));
                } else {
                    buttons.push(button);
                }
            }
            dialog
                .when(!choices.is_empty(), |dialog| {
                    dialog.child(v_flex().gap_2().children(choices))
                })
                .footer(footer.children(buttons.into_iter().rev()))
        })
    }

    /// Bind each button to the choice shown in the same render of the dialog.
    pub(super) fn choose<T: Copy + 'static, F>(
        self,
        w: &mut Window,
        cx: &mut App,
        dismiss: &str,
        build: F,
    ) -> impl Future<Output = Option<T>> + use<T, F>
    where
        F: Fn(Dialog, DialogFooter, &Reply<T>, &App) -> Dialog + 'static,
    {
        let (tx, rx) = smol::channel::bounded(1);
        let Self { title, detail } = self;
        let dismiss = SharedString::from(dismiss.to_owned());
        w.open_dialog(cx, move |dialog, _, cx| {
            let dialog = dialog
                .centered()
                .entrance(DialogEntrance::FadeSlide)
                .w(px(464.))
                .p_5()
                .close_button(false)
                .title(title.clone())
                .when(!detail.is_empty(), |dialog| {
                    dialog.child(
                        div()
                            .text_size(px(14.))
                            .line_height(relative(1.55))
                            .text_color(cx.theme().muted_foreground)
                            .whitespace_normal()
                            .child(detail.clone()),
                    )
                });
            let cancel = tx.clone();
            let close = tx.clone();
            let footer = DialogFooter::new().flex_wrap().gap_2().child(
                Button::new("dismiss")
                    .h(px(34.))
                    .px_4()
                    .label(dismiss.clone())
                    .on_click(move |_, w, cx| {
                        cancel.close();
                        w.close_dialog(cx);
                    }),
            );
            build(dialog, footer, &Reply(tx.clone()), cx)
                // Enter belongs to a focused button, never to an implicit destructive action.
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, _| {
                    close.close();
                })
        });
        async move { rx.recv().await.ok() }
    }
}
