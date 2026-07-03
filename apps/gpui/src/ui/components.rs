//! Styled primitives shared across surfaces. Geometry/colors follow
//! docs/spec/settings-visual.md; grow this file as surfaces land — never
//! hardcode colors at call sites.

use crate::theme::Theme;
use gpui::{div, prelude::*, px, App, ClickEvent, Div, ElementId, SharedString, Stateful, Window};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// Filled `--color-primary` (Connect, Send).
    Primary,
    /// Bordered neutral (Cancel, Close).
    Secondary,
    /// Filled `--color-danger` (Full reset, Delete).
    Danger,
    /// Text-only link-style (Forget password, Reset to default).
    Link,
}

/// A themed button. `RenderOnce` component so call sites stay declarative.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: ButtonKind,
    disabled: bool,
    on_click: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        kind: ButtonKind::Secondary,
        disabled: false,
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
                .text_color(colors.primary)
                .hover(|s| s.text_color(colors.primary_hover)),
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
