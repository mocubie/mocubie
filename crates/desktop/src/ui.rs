//! Shared density, color and motion for native desktop windows.
use super::*;

pub(super) const CONTROL_HEIGHT: Pixels = px(35.);
pub(super) const CONTROL_RADIUS: Pixels = px(6.);
pub(super) const PANEL_RADIUS: Pixels = px(10.);
pub(super) const BODY_SIZE: Pixels = px(14.);
pub(super) const CAPTION_SIZE: Pixels = px(12.5);

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) enum Accent {
    #[default]
    Jade,
    Ocean,
    Iris,
    Graphite,
}

impl Accent {
    pub const ALL: [Self; 4] = [Self::Jade, Self::Ocean, Self::Iris, Self::Graphite];
    pub fn key(self) -> &'static str {
        match self {
            Self::Jade => "jade",
            Self::Ocean => "ocean",
            Self::Iris => "iris",
            Self::Graphite => "graphite",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Jade => t("Jade"),
            Self::Ocean => t("Ocean"),
            Self::Iris => t("Iris"),
            Self::Graphite => t("Graphite"),
        }
    }
    fn colors(self, dark: bool) -> [Hsla; 5] {
        // Filled action, pressed action, focus ring, selected row, selected text.
        let colors = match (self, dark) {
            (Self::Jade, false) => [0x007c5b, 0x005d43, 0x32967b, 0xe0f2eb, 0x006c50],
            (Self::Jade, true) => [0x078363, 0x006c52, 0x50c9a1, 0x23463e, 0x74e4c0],
            (Self::Ocean, false) => [0x1863b8, 0x124988, 0x4184cf, 0xe3effe, 0x18599e],
            (Self::Ocean, true) => [0x286bc3, 0x19529d, 0x6daefa, 0x233e5e, 0x96c9ff],
            (Self::Iris, false) => [0x6b50bc, 0x503994, 0x9377dd, 0xf0ebff, 0x5836a7],
            (Self::Iris, true) => [0x7859c5, 0x5e45a2, 0xab99f4, 0x40365d, 0xcebbff],
            (Self::Graphite, false) => [0x485461, 0x343e49, 0x657481, 0xe6ebef, 0x34414e],
            (Self::Graphite, true) => [0x5d6b7a, 0x4a5664, 0xa6b4c4, 0x3a4550, 0xe4eaf1],
        };
        colors.map(|v| Hsla::from(rgb(v)))
    }
    pub fn swatch(self, dark: bool) -> Hsla {
        self.colors(dark)[0]
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn title(self) -> &'static str {
        match self {
            Self::System => t("Follow system"),
            Self::Light => t("Light"),
            Self::Dark => t("Dark"),
        }
    }

    pub fn resolve(self, system: WindowAppearance) -> ThemeMode {
        match self {
            Self::System => system.into(),
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Appearance {
    pub theme: ThemePreference,
    pub accent: Accent,
    pub reduce_motion: bool,
    #[cfg(any(windows, target_os = "macos"))]
    pub material: backdrop::Material,
}

impl Appearance {
    pub fn read(prefs: &Value) -> Self {
        Self {
            theme: serde_json::from_value(prefs["theme"].clone()).unwrap_or_default(),
            accent: Accent::ALL
                .into_iter()
                .find(|v| prefs["accent"] == v.key())
                .unwrap_or_default(),
            reduce_motion: prefs["reduceMotion"] == true,
            #[cfg(any(windows, target_os = "macos"))]
            material: backdrop::Material::read(prefs),
        }
    }
}

/// Theme inputs for pointer feedback, independent of selection and focus.
struct HoverPalette {
    surface: Hsla,
    foreground: Hsla,
    filled_lightness: f32,
}

impl HoverPalette {
    fn for_mode(dark: bool) -> Self {
        let gray = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        Self {
            surface: gray(0xededed, 0x414141),
            foreground: gray(0x222222, 0xf5f5f5),
            filled_lightness: 0.90,
        }
    }

    // Darken colored actions without changing their hue or saturation.
    fn filled(&self, color: Hsla) -> Hsla {
        Hsla {
            l: color.l * self.filled_lightness,
            ..color
        }
    }

    fn caption_fills(&self, close: bool) -> (Hsla, Hsla) {
        if close {
            let red = Hsla::from(rgb(0xc4314b));
            (red, self.filled(red))
        } else {
            // Let the title bar material show through the neutral hover.
            (self.foreground.opacity(0.08), self.foreground.opacity(0.14))
        }
    }

    fn apply(&self, c: &mut component::ThemeColor) {
        // GPUI Kit reads accent for ghost buttons and menu rows.
        c.accent = self.surface;
        c.accent_foreground = self.foreground;
        c.list_hover = self.surface;
        c.table_hover = self.surface;
        c.secondary_hover = self.surface;
        c.button_hover = self.surface;
        c.button_secondary_hover = self.surface;
        c.link_hover = self.foreground;
        c.primary_hover = self.filled(c.primary);
        c.danger_hover = self.filled(c.danger);
        c.button_primary_hover = self.filled(c.button_primary);
        c.button_danger_hover = self.filled(c.button_danger);
    }
}

pub(super) fn apply_palette(theme: &mut Theme, dark: bool, appearance: Appearance) {
    let pair = |a, b| Hsla::from(rgb(if dark { b } else { a }));
    let [primary, pressed, ring, selected, highlight] = appearance.accent.colors(dark);
    theme.font_size = px(15.);
    theme.radius = CONTROL_RADIUS;
    theme.radius_lg = PANEL_RADIUS;
    theme.motion = Default::default();
    if appearance.reduce_motion {
        theme.motion.duration_fast = Duration::from_millis(1);
        theme.motion.duration_normal = Duration::from_millis(1);
        theme.motion.duration_slow = Duration::from_millis(1);
    } else {
        theme.motion.duration_normal = Duration::from_millis(155);
    }
    theme.shadow = false;
    // Keep the focus indicator inside scroll viewports at every scale.
    theme.focus_ring = false;
    let c = &mut theme.colors;
    c.background = pair(0xffffff, 0x262626);
    c.foreground = pair(0x1d1d1d, 0xf1f1f1);
    c.muted_foreground = pair(0x686868, 0xb6b6b6);
    c.muted = pair(0xeeeeee, 0x343434);
    c.border = pair(0xe3e3e3, 0x3d3d3d);
    c.input = pair(0xd4d4d4, 0x535353);
    c.title_bar = pair(0xf3f3f3, 0x1d1d1d);
    c.title_bar_border = c.border;
    c.primary = primary;
    c.primary_active = pressed;
    c.button = pair(0xfdfdfd, 0x303030);
    c.button_active = pair(0xe2e2e2, 0x494949);
    c.button_foreground = c.foreground;
    c.button_primary = c.primary;
    c.button_primary_active = c.primary_active;
    c.primary_foreground = white();
    c.button_primary_foreground = white();
    c.ring = ring;
    c.switch_thumb = white();
    c.switch = pair(0xbebebe, 0x585858);
    c.caret = c.ring;
    c.selection = c.ring.opacity(0.23);
    c.warning = pair(0x995600, 0xffc566);
    c.list_active = selected;
    c.list_highlight_foreground = highlight;
    c.list_active_border = ring;
    c.drop_target = ring.opacity(0.15);
    c.popover = c.background;
    c.popover_foreground = c.foreground;
    c.link = highlight;
    c.list = c.background;
    c.list_even = c.background;
    c.list_head = c.title_bar;
    c.table = c.background;
    c.table_active = selected;
    c.table_active_border = ring;
    c.table_row_border = c.border;
    c.table_head = c.title_bar;
    c.table_head_foreground = c.foreground;
    c.table_foot = c.title_bar;
    c.table_foot_foreground = c.muted_foreground;
    c.table_even = pair(0xf9f9f9, 0x2a2a2a);
    c.scrollbar = transparent_black();
    c.scrollbar_thumb = c.foreground.opacity(if dark { 0.27 } else { 0.21 });
    c.scrollbar_thumb_hover = c.foreground.opacity(0.42);
    c.overlay = pair(0x151515, 0x060606).opacity(if dark { 0.55 } else { 0.25 });
    c.button_danger = pair(0xba343e, 0xbe3b45);
    c.button_danger_active = pair(0x9c2731, 0x9d2a33);
    c.button_danger_foreground = white();
    HoverPalette::for_mode(dark).apply(c);
    theme.tokens = (&*c).into();
}

pub(super) fn emphasis(cx: &App) -> Hsla {
    cx.theme().list_highlight_foreground
}

pub(super) fn option_check(cx: &App) -> Icon {
    Icon::new(Glyph::Check).text_color(emphasis(cx))
}

pub(super) fn status_check(cx: &App) -> Icon {
    icon(Glyph::CircleCheck)
        .flex_shrink_0()
        .text_color(emphasis(cx))
}

pub(super) fn ready_status(label: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .gap_1()
        .child(status_check(cx))
        .child(label)
}

pub(super) fn dropdown_arrow(open: bool, cx: &App) -> Icon {
    icon(if open {
        Glyph::ChevronUp
    } else {
        Glyph::ChevronDown
    })
    .text_color(cx.theme().muted_foreground)
}

pub(super) fn menu_option(
    label: impl Into<SharedString>,
    checked: bool,
    cx: &App,
) -> component::menu::PopupMenuItem {
    // Kit's built-in right check inherits the text color. Hide the leading slot
    // and match the combobox layout while keeping native selection semantics.
    let label = label.into();
    let title = label.clone();
    let check = option_check(cx)
        .xsmall()
        .flex_shrink_0()
        .when(!checked, |icon| icon.invisible());
    component::menu::PopupMenuItem::element(move |_, _| {
        h_flex()
            .flex_auto()
            .min_w_0()
            .gap_x_1()
            .child(div().flex_auto().min_w_0().truncate().child(title.clone()))
            .child(check.clone())
    })
    .accessibility_label(label)
    .icon(Icon::empty().hidden())
    .checked(checked)
}

pub(super) fn tint(cx: &App) -> Hsla {
    cx.theme().list_active
}
pub(super) fn selected(cx: &App) -> Hsla {
    cx.theme().button_active
}
pub(super) fn surface(cx: &App) -> Hsla {
    cx.theme().title_bar
}
/// The root paints one tint behind both the shell and the title bar.
pub(super) fn window_surface(cx: &App) -> Hsla {
    #[cfg(any(windows, target_os = "macos"))]
    if backdrop::current(cx) != backdrop::Material::Opaque {
        return transparent_black();
    }
    surface(cx)
}

#[cfg(target_os = "macos")]
pub(super) fn header_tools(id: &'static str, controls: Div, w: &mut Window, cx: &mut App) -> Div {
    if backdrop::current(cx) == backdrop::Material::LiquidGlass {
        glass::toolbar(id, controls, w, cx)
    } else {
        controls
    }
}

pub(super) fn depth(y: f32, blur: f32, alpha: f32) -> BoxShadow {
    BoxShadow::new(px(0.), px(y), Hsla::from(rgb(0x000000)).opacity(alpha)).blur_radius(px(blur))
}

pub(super) const HEADER_HEIGHT: Pixels = px(52.);
const HEADER_BUTTON_SIDE: Pixels = px(32.);
const HEADER_BUTTON_RADIUS: Pixels = px(8.);

/// A translucent neutral overlay works on both the caption and segmented controls.
pub(super) fn header_button_variant(cx: &App) -> component::button::ButtonCustomVariant {
    let palette = HoverPalette::for_mode(cx.theme().is_dark());
    let (hover, pressed) = palette.caption_fills(false);
    component::button::ButtonCustomVariant::new(cx)
        .hover(hover)
        .active(pressed)
}

pub(super) fn header_button(id: &'static str, cx: &App) -> Button {
    let button = Button::new(id)
        .custom(header_button_variant(cx))
        .size(HEADER_BUTTON_SIDE)
        .rounded(HEADER_BUTTON_RADIUS);
    #[cfg(target_os = "macos")]
    if backdrop::current(cx) == backdrop::Material::LiquidGlass {
        return button.rounded(HEADER_BUTTON_SIDE / 2.);
    }
    button
}

pub(super) fn development_mark(id: impl Into<ElementId>, color: Hsla) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Image)
        .aria_label(t("Development folder"))
        .flex_shrink_0()
        .child(icon(Glyph::Hammer).text_color(color))
        .tooltip(|w, cx| component::tooltip::Tooltip::new(t("Development folder")).build(w, cx))
}

pub(super) fn header_separator(cx: &App) -> Div {
    div()
        .mx_2()
        .w(px(1.))
        .h(px(18.))
        .bg(cx.theme().foreground.opacity(0.15))
}

pub(super) fn caption_separator(cx: &App) -> Option<Div> {
    // On macOS the system controls sit on the left, before the window title.
    (!cfg!(target_os = "macos")).then(|| header_separator(cx))
}

#[derive(IntoElement)]
pub(super) struct WindowHeader(TitleBar);

pub(super) fn title_bar(cx: &App) -> WindowHeader {
    WindowHeader(
        TitleBar::new()
            .h(HEADER_HEIGHT)
            .when(cfg!(target_os = "macos"), |bar| bar.pr(px(12.)))
            .bg(window_surface(cx))
            .border_color(transparent_black()),
    )
}

impl WindowHeader {
    pub(super) fn on_close_window(
        self,
        close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self(self.0.on_close_window(close))
    }
}

impl ParentElement for WindowHeader {
    fn extend(&mut self, children: impl IntoIterator<Item = AnyElement>) {
        self.0.extend(children);
    }
}

impl RenderOnce for WindowHeader {
    #[cfg(not(windows))]
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.0
    }

    #[cfg(windows)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let controls = window.window_controls();
        let palette = HoverPalette::for_mode(cx.theme().is_dark());
        let button = |area, label: &'static str, glyph: &'static [u8]| {
            let close = area == WindowControlArea::Close;
            let (hover, pressed) = palette.caption_fills(close);
            let icon = svg()
                .data(glyph)
                .size(px(16.))
                .text_color(palette.foreground.opacity(0.82))
                .when(close, |icon| {
                    icon.group_hover(label, |s| s.text_color(white()))
                });
            // Keep the full-height native hit areas for snap layouts and extend
            // Close to the right edge. Only the inset square changes color.
            h_flex()
                .id(label)
                .group(label)
                .role(Role::Button)
                .aria_label(t(label))
                .window_control_area(area)
                .h_full()
                .flex_shrink_0()
                .pl(px(1.))
                .pr(px(if close { 7. } else { 1. }))
                .child(
                    h_flex()
                        .id("face")
                        .size(HEADER_BUTTON_SIDE)
                        .rounded(HEADER_BUTTON_RADIUS)
                        .justify_center()
                        .group_hover(label, |s| s.bg(hover))
                        .group_active(label, |s| s.bg(pressed))
                        .child(icon),
                )
        };
        h_flex()
            .w_full()
            .h(HEADER_HEIGHT)
            .flex_shrink_0()
            .bg(window_surface(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.0.window_controls(false)),
            )
            .when(controls.minimize, |row| {
                row.child(button(
                    WindowControlArea::Min,
                    "Minimize",
                    include_bytes!("../assets/window-minimize.svg"),
                ))
            })
            .when(controls.maximize, |row| {
                row.child(if window.is_maximized() {
                    button(
                        WindowControlArea::Max,
                        "Restore",
                        include_bytes!("../assets/window-restore.svg"),
                    )
                } else {
                    button(
                        WindowControlArea::Max,
                        "Maximize",
                        include_bytes!("../assets/window-maximize.svg"),
                    )
                })
            })
            .child(button(
                WindowControlArea::Close,
                "Close",
                include_bytes!("../assets/window-close.svg"),
            ))
    }
}

pub(super) fn motion(
    id: impl Into<base::motion::TransitionId>,
    target: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    base::motion::transition(
        id,
        if target { 1. } else { 0. },
        base::motion::Transition::new(cx.theme().motion.duration_normal),
        window,
        cx,
    )
}

fn tab_body(
    id: &'static str,
    label: impl IntoElement,
    active: bool,
    amount: f32,
    cx: &App,
) -> Stateful<Div> {
    let (hover, _) = HoverPalette::for_mode(cx.theme().is_dark()).caption_fills(false);
    h_flex()
        .id(id)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .cursor_pointer()
        .justify_center()
        .text_color(
            cx.theme()
                .muted_foreground
                .blend(cx.theme().foreground.opacity(amount)),
        )
        // Only paint changes with selection. Font metrics must stay stable.
        .font_weight(FontWeight::MEDIUM)
        .when(!active, |v| v.hover(move |v| v.bg(hover)))
        .child(label)
}

pub(super) fn tab(
    id: &'static str,
    label: impl IntoElement,
    active: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let amount = motion(id, active, window, cx);
    tab_body(id, label, active, amount, cx)
        .px(px(15.))
        .h(px(32.))
        .rounded(px(8.))
        .bg(cx.theme().background.opacity(amount))
        .border_1()
        .border_color(cx.theme().border.opacity(amount))
}

pub(super) fn header_tab(
    id: &'static str,
    label: impl IntoElement,
    active: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let amount = motion(id, active, window, cx);
    let tab = tab_body(id, label, active, amount, cx)
        .role(Role::Tab)
        .aria_selected(active)
        .flex_shrink_0();
    #[cfg(target_os = "macos")]
    if backdrop::current(cx) == backdrop::Material::LiquidGlass {
        // Keep the two tabs and the glass inset within the same 260pt strip.
        return tab
            .w(px(124.))
            .h(px(32.))
            .rounded(px(16.))
            .bg(cx.theme().foreground.opacity(0.12 * amount));
    }
    tab.w(px(128.))
        .h(px(36.))
        .pt(px(2.))
        .rounded_t(CONTROL_RADIUS)
        .border_b_2()
        .border_color(emphasis(cx).opacity(amount))
}

fn focus_amount<T: Focusable + 'static>(input: &Entity<T>, w: &mut Window, cx: &mut App) -> f32 {
    let focused = input.read(cx).focus_handle(cx).is_focused(w);
    motion(
        ElementId::from(("focus", input.entity_id())),
        focused,
        w,
        cx,
    )
}

fn field_colors(theme: &Theme, amount: f32, header: bool) -> (Hsla, Hsla) {
    let edge = theme.ring.opacity(0.75 * amount);
    if header {
        // An idle search field lets the title bar's translucent fill show through.
        (theme.background.opacity(0.86 * amount), edge)
    } else {
        let fill = theme
            .background
            .blend(theme.muted.opacity(0.45 * (1. - amount)));
        (fill, theme.border.blend(edge))
    }
}

fn single_line(input: &Entity<InputState>, w: &mut Window, cx: &mut App, header: bool) -> Input {
    let amount = focus_amount(input, w, cx);
    let (fill, edge) = field_colors(cx.theme(), amount, header);
    // Reserve the same one-pixel edge in every state, including transparent edges.
    Input::new(input)
        .min_h(CONTROL_HEIGHT)
        .min_w_0()
        .text_size(BODY_SIZE)
        .bg(fill)
        .focus_bordered(false)
        .border_1()
        .border_color(edge)
}

pub(super) fn input_field(input: &Entity<InputState>, w: &mut Window, cx: &mut App) -> Input {
    single_line(input, w, cx, false)
}

/// Match the path editor while keeping the entire selection clickable.
pub(super) fn path_selection_button(
    id: impl Into<ElementId>,
    caption: String,
    count: usize,
    cx: &App,
) -> Button {
    let (fill, edge) = field_colors(cx.theme(), 0., false);
    let label = if count == 1 {
        // Reserve room for the clear button and wrap the full path on hover.
        path_line("path", caption.clone(), cx).mr(px(24.))
    } else {
        note(caption.clone(), cx).id("caption").truncate()
    };
    Button::new(id)
        .w_full()
        .min_w_0()
        .h(CONTROL_HEIGHT)
        .px(component::Size::Medium.input_px())
        .rounded(CONTROL_RADIUS)
        .bg(fill)
        .border_color(edge)
        .cursor_pointer()
        .accessibility_label(caption)
        .child(
            label
                .flex_1()
                .text_size(BODY_SIZE)
                .font_weight(FontWeight::NORMAL)
                .when(count > 0, |v| v.text_color(cx.theme().foreground)),
        )
}

pub(super) fn header_search(input: &Entity<InputState>, w: &mut Window, cx: &mut App) -> Input {
    single_line(input, w, cx, true)
}

pub(super) fn search_box(
    id: &'static str,
    search: Input,
    w: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let field = div()
        .id(id)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .min_w_0();
    #[cfg(target_os = "macos")]
    if backdrop::current(cx) == backdrop::Material::LiquidGlass {
        let content = div().w_full().min_w_0().child(search.rounded(px(16.)));
        return field.child(glass::search("glass-search", content, w, cx));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = w;
    field
        .rounded(px(8.))
        .bg(cx
            .theme()
            .foreground
            .opacity(if cx.theme().is_dark() { 0.08 } else { 0.05 }))
        .child(search.rounded(px(8.)))
}

pub(super) fn text_area(input: &Entity<TextareaState>, w: &mut Window, cx: &mut App) -> Textarea {
    let amount = focus_amount(input, w, cx);
    let (fill, edge) = field_colors(cx.theme(), amount, false);
    Textarea::new(input)
        .bordered(false)
        .border_1()
        .border_color(edge)
        .bg(fill)
}

pub(super) fn badge(label: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .px(px(8.))
        .py(px(2.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .rounded(px(7.))
        .bg(tint(cx))
        .text_color(emphasis(cx))
        .child(label.into())
}

pub(super) fn section_count(count: usize, cx: &App) -> Div {
    note(count.to_string(), cx)
        .px(px(7.))
        .rounded(px(7.))
        .bg(cx.theme().muted)
        .font_weight(FontWeight::MEDIUM)
}

pub(super) fn section(title: impl Into<SharedString>, count: usize, cx: &App) -> Div {
    h_flex()
        .gap_2()
        .child(heading(title))
        .child(section_count(count, cx))
}

/// Shared header for expandable settings and form sections. Only the header
/// toggles the section, so interacting with an editor never closes it.
pub(super) struct Disclosure {
    id: String,
    glyph: Glyph,
    title: String,
    title_suffix: Option<AnyElement>,
    subtitle: String,
    summary: Option<AnyElement>,
}

impl Disclosure {
    pub fn new(
        id: impl Into<String>,
        glyph: Glyph,
        title: impl Into<String>,
        subtitle: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            glyph,
            title: title.into(),
            title_suffix: None,
            subtitle: subtitle.into(),
            summary: None,
        }
    }

    pub fn title_suffix(mut self, suffix: impl IntoElement) -> Self {
        self.title_suffix = Some(suffix.into_any_element());
        self
    }

    pub fn summary(mut self, summary: impl IntoElement) -> Self {
        self.summary = Some(summary.into_any_element());
        self
    }

    pub fn render(
        self,
        content: Option<impl IntoElement>,
        toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Div {
        let open = content.is_some();
        let color = cx.theme().muted_foreground;
        let title = one_line(
            format!("{}-title", self.id),
            self.title.clone(),
            self.title,
            cx,
        )
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.))
        .text_color(cx.theme().foreground);
        let text = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(3.))
            .child(match self.title_suffix {
                Some(suffix) => h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(title)
                    .child(suffix)
                    .into_any_element(),
                None => title.into_any_element(),
            })
            .when(!self.subtitle.is_empty(), |v| {
                v.child(
                    one_line(
                        format!("{}-subtitle", self.id),
                        self.subtitle.clone(),
                        self.subtitle.clone(),
                        cx,
                    )
                    .when(self.subtitle.contains(['\\', '/']), |v| {
                        v.text_ellipsis_middle()
                    })
                    .text_size(px(12.5))
                    .font_weight(FontWeight::NORMAL),
                )
            });
        let header = h_flex()
            .min_w_0()
            .w_full()
            .gap_2()
            .child(icon(self.glyph).size(px(17.)).text_color(color))
            .child(text)
            .children(self.summary)
            .child(
                icon(if open {
                    Glyph::ChevronUp
                } else {
                    Glyph::ChevronDown
                })
                .size(px(17.))
                .text_color(color),
            );
        v_flex()
            .min_w_0()
            .min_h_0()
            .w_full()
            .flex_shrink_0()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(10.))
            .overflow_hidden()
            .child(
                Button::new(self.id)
                    .ghost()
                    .w_full()
                    .rounded(px(9.))
                    .when(open, |button| button.rounded_b_none())
                    .px_3()
                    .h(px(if self.subtitle.is_empty() { 42. } else { 58. }))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .child(header)
                    .on_click(toggle),
            )
            .when_some(content, |d, body| {
                d.child(
                    div()
                        .min_h_0()
                        .min_w_0()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(body),
                )
            })
    }
}

pub(super) fn action_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .h(px(40.))
        .rounded(px(7.))
        .cursor_pointer()
        .shadow_none()
}

pub(super) fn one_line_text(label: String) -> String {
    if label.contains(['\n', '\r', '\t']) {
        label.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        label
    }
}

/// Keep labels on one line. The original string is always available to hover.
pub(super) fn one_line(
    id: impl Into<ElementId>,
    label: String,
    full: String,
    cx: &App,
) -> Stateful<Div> {
    note(one_line_text(label), cx)
        .id(id)
        .truncate()
        .tooltip(move |w, cx| {
            component::tooltip::Tooltip::new(full.clone())
                .max_w(px(480.))
                .build(w, cx)
        })
}

/// Native middle ellipsis preserves the drive and file name at any DPI.
pub(super) fn path_line(id: impl Into<ElementId>, path: String, cx: &App) -> Stateful<Div> {
    one_line(id, path.clone(), path, cx).text_ellipsis_middle()
}

/// Put transient messages into the window's existing header or status line.
/// Long diagnostics can be opened, searched and copied without moving controls.
pub(super) fn feedback(
    id: impl Into<ElementId>,
    message: String,
    error: bool,
    cx: &App,
) -> Stateful<Div> {
    let color = if error {
        cx.theme().danger
    } else {
        emphasis(cx)
    };
    one_line(id, message.clone(), message.clone(), cx)
        .text_color(color)
        .min_w_0()
        .cursor_pointer()
        .on_click(move |_, _, cx| document::open(t("Details").to_string(), message.clone(), cx))
}

pub(super) fn preparation_label(task: &mocubie_core::Preparation) -> String {
    use mocubie_core::PreparationPhase::*;
    if task.cancelled() {
        return t("Cancelling…").to_owned();
    }
    let status = task.progress();
    let label = match status.phase {
        Checking => t("Checking runtime…"),
        Python => t("Preparing Python…"),
        Dependencies => t("Resolving dependencies…"),
        Downloading if status.detail.parse::<usize>().is_ok() => t("Completed npm requests"),
        Downloading => t("Downloading dependencies…"),
        Installing => t("Installing dependencies…"),
        Verifying => t("Verifying environment…"),
    };
    if status.detail.is_empty() {
        label.into()
    } else {
        format!("{label}  {}", status.detail)
    }
}

pub(super) fn download_label(size: u64) -> String {
    format!(
        "{}  ≈ {}  ·  {}",
        t("Dependency download"),
        bytes(Some(size)),
        t("Before cache reuse")
    )
}

pub(super) fn bytes(value: Option<u64>) -> String {
    let Some(value) = value else {
        return t("Unknown").into();
    };
    if value < 1024 {
        return format!("{value} B");
    }
    let mut n = value as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        n /= 1024.;
        if n < 1024. {
            return format!("{n:.1} {unit}");
        }
    }
    unreachable!()
}
pub(super) fn path_input(
    id: impl Into<ElementId>,
    input: &Entity<InputState>,
    w: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let path = input.read(cx).value().to_string();
    div()
        .id(id)
        .min_w_0()
        .when(!path.is_empty(), |v| {
            v.tooltip(move |w, cx| {
                component::tooltip::Tooltip::new(path.clone())
                    .max_w(px(480.))
                    .build(w, cx)
            })
        })
        .child(input_field(input, w, cx).cleanable(true))
}

#[cfg(test)]
mod tests {
    use super::{Theme, apply_palette};

    #[test]
    fn theme_follows_system_by_default_and_respects_explicit_choices() {
        use super::{Appearance, ThemeMode, ThemePreference, WindowAppearance};
        use serde_json::json;

        for prefs in [json!({}), json!({"theme":"unknown"}), json!({"dark":true})] {
            assert_eq!(Appearance::read(&prefs).theme, ThemePreference::System);
        }
        for (choice, light, dark) in [
            (ThemePreference::System, ThemeMode::Light, ThemeMode::Dark),
            (ThemePreference::Light, ThemeMode::Light, ThemeMode::Light),
            (ThemePreference::Dark, ThemeMode::Dark, ThemeMode::Dark),
        ] {
            let theme = Appearance::read(&json!({"theme":choice})).theme;
            assert_eq!(theme, choice);
            assert_eq!(theme.resolve(WindowAppearance::Light), light);
            assert_eq!(theme.resolve(WindowAppearance::Dark), dark);
        }
    }

    #[test]
    fn focus_uses_the_accent_border_and_lifts_the_search_fill() {
        for dark in [false, true] {
            for accent in super::Accent::ALL {
                let mut theme = Theme::default();
                apply_palette(
                    &mut theme,
                    dark,
                    super::Appearance {
                        accent,
                        ..Default::default()
                    },
                );
                let (idle, edge) = super::field_colors(&theme, 0., true);
                assert_eq!((idle.a, edge.a), (0., 0.));
                let (fill, focus) = super::field_colors(&theme, 1., true);
                assert!(fill.a > 0.8);
                assert_eq!(focus.h, theme.ring.h);
                assert!(focus.a > 0.5 && focus.a < 1.);
                let (_, idle_edge) = super::field_colors(&theme, 0., false);
                let (normal_fill, normal_edge) = super::field_colors(&theme, 1., false);
                assert_eq!(idle_edge, theme.border);
                assert_eq!(normal_fill, theme.background);
                assert_ne!(normal_edge, idle_edge);
            }
        }
    }

    #[test]
    fn appearance_preferences_keep_neutral_hover_and_solid_actions() {
        use super::{Accent, Appearance};
        assert_eq!(
            Appearance::read(&serde_json::json!({"accent":"removed"})).accent,
            Accent::Jade
        );
        for accent in Accent::ALL {
            let mut theme = Theme::default();
            let mut prefs =
                Appearance::read(&serde_json::json!({"accent":accent.key(),"reduceMotion":true}));
            assert_eq!(prefs.accent, accent);
            for dark in [true, false] {
                apply_palette(&mut theme, dark, prefs);
                assert_eq!(theme.motion.duration_normal.as_millis(), 1);
                assert_eq!(theme.button_primary, accent.swatch(dark));
                assert_eq!(theme.button_primary_hover.h, theme.button_primary.h);
                assert_eq!(theme.list_hover.s, 0.);
            }
            prefs.reduce_motion = false;
            apply_palette(&mut theme, false, prefs);
            assert!(theme.motion.duration_normal.as_millis() > 1);
        }
    }

    #[test]
    fn neutral_controls_hover_independently_of_selection() {
        for dark in [false, true] {
            let mut theme = Theme::default();
            apply_palette(&mut theme, dark, Default::default());
            for color in [
                theme.list_hover,
                theme.accent,
                theme.accent_foreground,
                theme.button_hover,
                theme.secondary_hover,
                theme.link_hover,
            ] {
                assert_eq!(color.s, 0.);
            }
            assert_ne!(theme.list_active, theme.list_hover);
        }
    }

    #[test]
    fn only_close_uses_a_red_caption_fill() {
        for dark in [false, true] {
            let palette = super::HoverPalette::for_mode(dark);
            let (hover, pressed) = palette.caption_fills(false);
            assert_eq!(hover.s, 0.);
            assert_eq!(pressed.s, 0.);
            assert!(0. < hover.a && hover.a < pressed.a && pressed.a < 1.);
            let (hover, pressed) = palette.caption_fills(true);
            assert_eq!(hover, super::Hsla::from(super::rgb(0xc4314b)));
            assert_eq!(pressed.h, hover.h);
            assert!(pressed.l < hover.l);
        }
    }

    #[test]
    fn button_backgrounds_are_solid_in_all_states() {
        for dark in [false, true] {
            let mut theme = Theme::default();
            apply_palette(&mut theme, dark, Default::default());
            let tokens = &theme.tokens;
            for token in [
                tokens.button,
                tokens.button_hover,
                tokens.button_active,
                tokens.button_primary,
                tokens.button_primary_hover,
                tokens.button_primary_active,
                tokens.button_danger,
                tokens.button_danger_hover,
                tokens.button_danger_active,
            ] {
                assert_eq!(token.background, token.color.into());
            }
        }
    }

    #[test]
    fn filled_buttons_keep_their_color_on_hover() {
        for dark in [false, true] {
            let mut theme = Theme::default();
            apply_palette(&mut theme, dark, Default::default());
            for (normal, hover, pressed) in [
                (
                    theme.button_primary,
                    theme.button_primary_hover,
                    theme.button_primary_active,
                ),
                (
                    theme.button_danger,
                    theme.button_danger_hover,
                    theme.button_danger_active,
                ),
            ] {
                assert_eq!(hover.h, normal.h);
                assert_eq!(hover.s, normal.s);
                assert!(pressed.l < hover.l && hover.l < normal.l);
            }
        }
    }
}
