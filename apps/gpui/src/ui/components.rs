//! Styled primitives shared across surfaces. Geometry/colors follow
//! docs/spec/settings-visual.md; grow this file as surfaces land — never
//! hardcode colors at call sites.

use crate::theme::Theme;
use gpui::{div, prelude::*, px, App, ClickEvent, Div, ElementId, SharedString, Stateful, Window};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// Filled `--color-primary` (Send).
    Primary,
    /// Bordered neutral (Cancel, Close).
    Secondary,
    /// Filled `--color-danger` (Full reset, Delete).
    Danger,
    /// Text-only link-style (Forget password, Reset to default).
    Link,
    /// Inverse inline action button (settings-visual.md §Buttons): background
    /// `--color-text`, label `--color-bg`. Used for Change directory / Connect.
    Inline,
}

/// A themed button. `RenderOnce` component so call sites stay declarative.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: ButtonKind,
    disabled: bool,
    full_width: bool,
    on_click: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        kind: ButtonKind::Secondary,
        disabled: false,
        full_width: false,
        on_click: None,
    }
}

impl Button {
    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn primary(self) -> Self {
        self.kind(ButtonKind::Primary)
    }

    pub fn danger(self) -> Self {
        self.kind(ButtonKind::Danger)
    }

    pub fn link(self) -> Self {
        self.kind(ButtonKind::Link)
    }

    pub fn inline(self) -> Self {
        self.kind(ButtonKind::Inline)
    }

    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.global::<Theme>();
        let colors = t.colors;
        let bg_white = gpui::white();

        let mut el = div()
            .id(self.id)
            .px_3()
            .py_1p5()
            .rounded(px(8.))
            .text_size(px(13.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .when(self.full_width, |el| el.w_full())
            .child(self.label);

        el = match self.kind {
            ButtonKind::Primary => el
                .bg(colors.primary)
                .text_color(bg_white)
                .hover(|s| s.bg(colors.primary_hover)),
            ButtonKind::Secondary => el
                .bg(colors.bg)
                .text_color(colors.text)
                .border_1()
                .border_color(colors.border)
                .hover(|s| s.bg(colors.surface)),
            ButtonKind::Danger => el
                .bg(colors.danger)
                .text_color(bg_white)
                .hover(|s| s.opacity(0.9)),
            ButtonKind::Link => el
                .px_0()
                .py_0()
                .text_color(colors.muted)
                .underline()
                .text_size(px(12.))
                .hover(|s| s.opacity(0.6)),
            ButtonKind::Inline => el
                .py(px(10.))
                .px(px(12.))
                .rounded(px(10.))
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .bg(colors.text)
                .text_color(colors.bg)
                .hover(|s| s.opacity(0.9)),
        };

        if self.disabled {
            el = el.opacity(0.5).cursor_default();
        } else if let Some(on_click) = self.on_click {
            el = el.on_click(move |ev, window, cx| on_click(ev, window, cx));
        }
        el
    }
}

/// Section card per settings-visual: surface background, border, 12px radius.
pub fn card(cx: &App) -> Div {
    let colors = cx.global::<Theme>().colors;
    div()
        .bg(colors.surface)
        .border_1()
        .border_color(colors.border)
        .rounded(px(12.))
}

/// Section title: 12px uppercase, muted, 0.06em tracking.
pub fn section_title(label: impl Into<SharedString>, cx: &App) -> Div {
    let colors = cx.global::<Theme>().colors;
    div()
        .text_size(px(12.))
        .text_color(colors.muted)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label.into().to_uppercase())
}

/// Hoverable list row (sidebar rows, menu items).
pub fn list_row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let colors = cx.global::<Theme>().colors;
    div()
        .id(id.into())
        .w_full()
        .px_2()
        .py_1()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |s| s.bg(colors.border))
}

/// The 48×28 toggle switch (settings-visual.md §The switch). Track goes
/// `--color-border` → `--color-primary` when on; the 24px thumb slides
/// `translateX(20px)` (2px → 22px). GPUI has no CSS transition, so the slide is
/// instant with a subtle hover cue standing in for the 0.2s feel.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    on_toggle: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

pub fn switch(id: impl Into<ElementId>, on: bool) -> Switch {
    Switch {
        id: id.into(),
        on,
        on_toggle: None,
    }
}

impl Switch {
    pub fn on_toggle(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;
        let track_bg = if self.on { colors.primary } else { colors.border };
        let mut track = div()
            .id(self.id)
            .flex_none()
            .relative()
            .w(px(48.))
            .h(px(28.))
            .rounded(px(14.))
            .bg(track_bg)
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(if self.on { 22. } else { 2. }))
                    .w(px(24.))
                    .h(px(24.))
                    .rounded(px(12.))
                    .bg(colors.bg)
                    .shadow_sm(),
            );
        if let Some(on_toggle) = self.on_toggle {
            track = track.on_click(move |ev, window, cx| on_toggle(ev, window, cx));
        }
        track
    }
}

/// The 3-column equal-width segmented control (settings-visual.md §Appearance).
/// Inset bg-colored track inside a surface card; the active segment fills with
/// `--color-primary` and inverts its label to `--color-bg`. `on_select` is
/// called with the chosen index.
pub fn segmented_control(
    id_prefix: &str,
    segments: &[SharedString],
    active: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let colors = cx.global::<Theme>().colors;
    let mut track = div()
        .flex()
        .w_full()
        .gap(px(4.))
        .p(px(4.))
        .rounded(px(12.))
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border);

    for (i, label) in segments.iter().enumerate() {
        let is_active = i == active;
        let handler = on_select.clone();
        let mut seg = div()
            .id(ElementId::from(SharedString::from(format!("{id_prefix}-{i}"))))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .py(px(9.))
            .px(px(8.))
            .rounded(px(9.))
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .cursor_pointer()
            .child(label.clone());
        if is_active {
            seg = seg.bg(colors.primary).text_color(colors.bg);
        } else {
            let mut tint = colors.primary;
            tint.a = 0.12;
            seg = seg
                .text_color(colors.muted)
                .hover(move |s| s.bg(tint))
                .on_click(move |_, window, cx| handler(i, window, cx));
        }
        track = track.child(seg);
    }
    track
}
