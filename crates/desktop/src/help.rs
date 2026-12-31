//! One native viewer for the embedded manual and one per package source.
use super::*;
use mocubie_core::help::{Document, Manual, Target, resolve};
use reader::Reader;

mod builtin;
mod navigation;
mod reader;
mod view;

pub(super) enum WindowSlot {
    Opening(Option<Package>, Option<Target>),
    Open(AnyWindowHandle, WeakEntity<Viewer>),
}

pub(super) fn closed(id: WindowId, cx: &mut App) {
    cx.global_mut::<Desktop>()
        .guides
        .retain(|_, slot| !matches!(slot, WindowSlot::Open(window, _) if window.window_id() == id));
}

fn name(pkg: &Option<Package>) -> String {
    pkg.as_ref()
        .map_or_else(|| "Mocubie".into(), |p| display_text(&p.manifest["name"]))
}

fn caption(pkg: &Option<Package>) -> String {
    format!("{} · {}", name(pkg), t("User guide"))
}

pub(super) fn user_guide(cx: &mut App) {
    show(None, None, cx);
}

pub(super) fn guide_button(cx: &App) -> Button {
    ui::header_button("host-guide", cx)
        .occlude()
        .icon(icon(Glyph::CircleQuestionMark))
        .accessibility_label(t("User guide (F1)"))
        .tooltip(t("User guide (F1)"))
        .on_click(|_, _, cx| user_guide(cx))
}

pub(super) fn open(pkg: &Package, target: Option<&Value>, cx: &mut App) {
    if array(&pkg.manifest["docs"]).is_empty() {
        return;
    }
    show(Some(pkg.clone()), target.and_then(Target::reference), cx);
}

fn show(pkg: Option<Package>, target: Option<Target>, cx: &mut App) {
    let key = pkg.as_ref().map(Package::key);
    let guides = &mut cx.global_mut::<Desktop>().guides;
    match guides.get(&key) {
        Some(WindowSlot::Opening(..)) => {
            // GPUI creates the window asynchronously. Keep only the latest request.
            guides.insert(key, WindowSlot::Opening(pkg, target));
            return;
        }
        Some(WindowSlot::Open(handle, view)) => {
            let handle = *handle;
            if let Some(view) = view.upgrade()
                && handle
                    .update(cx, |_, w, cx| {
                        w.activate_window();
                        if let Some(pkg) = &pkg {
                            view.update(cx, |s, cx| s.visit(pkg.clone(), target.clone(), w, cx));
                        }
                    })
                    .is_ok()
            {
                return;
            }
        }
        None => {}
    }
    let title = caption(&pkg);
    cx.global_mut::<Desktop>()
        .guides
        .insert(key.clone(), WindowSlot::Opening(pkg, target));
    let lookup = key.clone();
    let opening = sizing::HELP.open(&title, cx, move |w, cx| {
        let guides = &mut cx.global_mut::<Desktop>().guides;
        let Some(WindowSlot::Opening(pkg, target)) = guides.remove(&lookup) else {
            unreachable!("only a new help window consumes its pending request")
        };
        let view = cx.new(|cx| Viewer::new(pkg, target, w, cx));
        cx.global_mut::<Desktop>().guides.insert(
            lookup,
            WindowSlot::Open(w.window_handle(), view.downgrade()),
        );
        view
    });
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            cx.update(|cx| {
                cx.global_mut::<Desktop>().guides.remove(&key);
            });
            return Err(error);
        }
        Ok(())
    })
    .detach_and_log_err(cx);
}

/// Re-index even when only the Markdown changed, without opening or activating a window.
pub(super) fn refresh(pkg: &Package, cx: &mut App) {
    match cx.global_mut::<Desktop>().guides.get_mut(&Some(pkg.key())) {
        Some(WindowSlot::Opening(previous, _)) => *previous = Some(pkg.clone()),
        Some(WindowSlot::Open(window, weak)) => {
            let handle = *window;
            let Some(view) = weak.upgrade() else { return };
            let _ = handle.update(cx, |_, w, cx| {
                view.update(cx, |s, cx| s.visit(pkg.clone(), s.location(), w, cx));
            });
        }
        None => {}
    }
}

pub(super) struct Viewer {
    pkg: Option<Package>,
    locale: String,
    focus: FocusHandle,
    docs: Vec<Document>,
    current: Option<usize>,
    sidebar: ScrollHandle,
    page: Option<Page>,
    error: Option<String>,
    // Each new navigation cancels the previous background read and its callback.
    loading: Option<Task<()>>,
    requested: Option<Target>,
}

struct Page {
    manual: Manual,
    reader: Entity<Reader>,
    selected: Option<usize>,
    missing: bool,
    jump: Option<navigation::Jump>,
    scroll: Option<ListOffset>,
    _watch: Subscription,
}

impl Viewer {
    fn new(
        pkg: Option<Package>,
        target: Option<Target>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut viewer = Self {
            pkg,
            locale: String::new(),
            focus: cx.focus_handle(),
            docs: Vec::new(),
            current: None,
            sidebar: ScrollHandle::new(),
            page: None,
            error: None,
            loading: None,
            requested: None,
        };
        viewer.navigate(target, w, cx);
        viewer
    }

    fn location(&self) -> Option<Target> {
        let Some(page) = &self.page else {
            return self.requested.clone();
        };
        let doc = &self.docs[self.current?];
        let anchor = if page.missing {
            self.requested.as_ref().and_then(|t| t.anchor.clone())
        } else {
            page.selected
                .and_then(|i| page.manual.sections[i].anchor.clone())
        };
        Some(Target {
            key: doc.key.clone(),
            anchor,
        })
    }

    fn visit(
        &mut self,
        pkg: Package,
        target: Option<Target>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pkg = Some(pkg);
        self.navigate(target, w, cx);
    }

    fn navigate(&mut self, target: Option<Target>, w: &mut Window, cx: &mut Context<Self>) {
        self.locale = cx.global::<Desktop>().locale.clone();
        self.page = None;
        self.current = None;
        self.requested = target.clone();
        self.loading = None;
        self.error = None;
        self.sidebar = ScrollHandle::new();
        w.focus(&self.focus, cx);
        w.set_window_title(&caption(&self.pkg));
        cx.notify();

        if let Some(pkg) = &self.pkg
            && pkg.locale() != self.locale
        {
            self.docs.clear();
            let pkg = pkg.clone();
            let locale = self.locale.clone();
            self.loading = Some(cx.spawn_in(w, async move |weak, cx| {
                let result = smol::unblock(move || pkg.translated(&locale)).await;
                let _ = weak.update_in(cx, |s, w, cx| {
                    s.loading = None;
                    match result {
                        Ok(pkg) => s.visit(pkg, target, w, cx),
                        Err(e) => {
                            s.error = Some(format!("{e:#}"));
                            cx.notify();
                        }
                    }
                });
            }));
            return;
        }

        self.docs = match &self.pkg {
            Some(pkg) => pkg.help_documents(),
            None => vec![builtin::guide(&self.locale)],
        };
        let Some(index) = resolve(&self.docs, target.as_ref()) else {
            if target.is_some() || self.docs.is_empty() {
                self.error = Some(
                    t(if self.docs.is_empty() {
                        "No documents available"
                    } else {
                        "Document unavailable"
                    })
                    .to_owned(),
                );
            }
            return;
        };
        self.current = Some(index);
        let doc = self.docs[index].clone();
        self.loading = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = smol::unblock(move || doc.read()).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.loading = None;
                match result {
                    Ok(manual) => {
                        let reader = cx.new(|cx| Reader::new(&manual.text, w, cx));
                        let watch = cx.observe(&reader, |_, _, cx| cx.notify());
                        reader.update(cx, |r, cx| r.focus(w, cx));
                        let anchor = target.as_ref().and_then(|t| t.anchor.as_deref());
                        let section = anchor.and_then(|id| manual.locate(id));
                        s.page = Some(Page {
                            manual,
                            reader,
                            selected: None,
                            missing: anchor.is_some() && section.is_none(),
                            jump: None,
                            scroll: None,
                            _watch: watch,
                        });
                        s.select(section, cx);
                    }
                    Err(e) => s.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        }));
    }
}
