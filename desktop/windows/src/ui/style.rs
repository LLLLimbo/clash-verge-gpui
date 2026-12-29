use std::sync::LazyLock;

use gpui::{
    App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Svg, div, prelude::FluentBuilder as _, px, rgb, svg,
};
use gpui_component::Theme;

pub(super) type Palette = &'static Colors;

pub(super) struct Colors {
    pub dark: bool,
    pub chrome: Hsla,
    pub secondary: Hsla,
    pub divider: Hsla,
    pub active: Hsla,
    pub outline: Hsla,
    pub bg: Hsla,
    pub surface: Hsla,
    pub subtle: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub blue: Hsla,
    pub pale: Hsla,
    pub green: Hsla,
    pub danger: Hsla,
    pub blush: Hsla,
}

pub(super) fn palette(cx: &App) -> Palette {
    static LIGHT: LazyLock<Colors> = LazyLock::new(|| Colors::new(false));
    static DARK: LazyLock<Colors> = LazyLock::new(|| Colors::new(true));
    if Theme::global(cx).is_dark() { &DARK } else { &LIGHT }
}

impl Colors {
    fn new(dark: bool) -> Self {
        let color = |light, night| rgb(if dark { night } else { light }).into();
        Self {
            dark,
            chrome: color(0xf5f5f5, 0x2e303d),
            secondary: color(0xfc9b76, 0xff9f0a),
            divider: color(0xe6e6e6, 0x3b3c49),
            active: color(0xd0e3f7, 0x214d81),
            outline: color(0xafafb3, 0x696a75),
            bg: color(0xececec, 0x1e1f27),
            surface: color(0xffffff, 0x282a36),
            subtle: color(0xf5f5f5, 0x2e303d),
            border: color(0xe0e0e0, 0x42444e),
            text: color(0x000000, 0xffffff),
            muted: color(0x717176, 0xaaaab4),
            blue: color(0x007aff, 0x0a84ff),
            pale: color(0xe1efff, 0x24334a),
            green: color(0x06943d, 0x30d158),
            danger: color(0xff3b30, 0xff453a),
            blush: color(0xffefee, 0x472d34),
        }
    }
}

pub(super) fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub(super) fn column() -> Div {
    div().flex().flex_col()
}

pub(super) fn panel(p: Palette) -> Div {
    column().bg(p.surface).rounded(px(8.)).overflow_hidden()
}

pub(super) fn label(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(size + 7.))
        .text_color(color)
        .child(text.into())
}

pub(super) fn strong(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    label(text, size, color).font_weight(FontWeight::SEMIBOLD)
}

pub(super) fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(format!("verge/{name}.svg"))
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

pub(super) fn tile(name: &'static str, color: Hsla, bg: Hsla) -> Div {
    row()
        .size(px(34.))
        .flex_shrink_0()
        .justify_center()
        .rounded(px(10.))
        .bg(bg)
        .child(icon(name, 18., color))
}

pub(super) fn badge(text: impl Into<SharedString>, color: Hsla, bg: Hsla) -> Div {
    label(text, 11., color)
        .px(px(8.))
        .py(px(2.))
        .rounded(px(7.))
        .flex_shrink_0()
        .bg(bg)
}

pub(super) fn dot(color: Hsla) -> Div {
    div().size(px(7.)).rounded_full().flex_shrink_0().bg(color)
}

pub(super) fn action(id: impl Into<ElementId>, glyph: &'static str, title: &'static str, p: Palette) -> Stateful<Div> {
    row()
        .id(id)
        .size(px(34.))
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .flex_shrink_0()
        .hover(move |b| b.bg(p.text.opacity(0.06)))
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(title).build(window, cx))
        .child(icon(glyph, 24., p.text))
}

pub(super) fn outlined(id: impl Into<ElementId>, text: &'static str, p: Palette) -> Stateful<Div> {
    row()
        .id(id)
        .flex_shrink_0()
        .justify_center()
        .h(px(30.))
        .px(px(9.))
        .gap(px(7.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.blue.opacity(0.50))
        .cursor_pointer()
        .hover(move |b| b.bg(p.blue.opacity(0.06)).border_color(p.blue))
        .child(label(text, 13., p.blue).font_weight(FontWeight::MEDIUM))
}

pub(super) fn button(id: impl Into<ElementId>, glyph: &'static str, text: &'static str, p: Palette) -> Stateful<Div> {
    row()
        .id(id)
        .flex_shrink_0()
        .justify_center()
        .cursor_pointer()
        .gap(px(6.))
        .h(px(31.))
        .px(px(9.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.blue.opacity(0.5))
        .hover(move |b| b.bg(p.blue.opacity(0.06)).border_color(p.blue))
        .child(icon(glyph, 17., p.blue))
        .when(!text.is_empty(), |b| b.child(label(text, 13., p.blue)))
}

pub(super) fn solid(id: &'static str, text: &'static str, p: Palette) -> Stateful<Div> {
    row()
        .id(id)
        .min_w(px(64.))
        .h(px(31.))
        .px(px(10.))
        .rounded(px(5.))
        .justify_center()
        .flex_shrink_0()
        .bg(p.blue)
        .cursor_pointer()
        .hover(move |b| b.bg(p.blue.opacity(0.85)))
        .child(strong(text, 13., gpui::white()))
}

pub(super) fn primary(id: impl Into<ElementId>, glyph: &'static str, text: &'static str) -> Stateful<Div> {
    row()
        .id(id)
        .flex_shrink_0()
        .justify_center()
        .cursor_pointer()
        .gap(px(6.))
        .h(px(34.))
        .px(px(13.))
        .rounded(px(4.))
        .bg(rgb(0x007aff))
        .hover(|b| b.bg(rgb(0x0061cd)))
        .child(icon(glyph, 15., rgb(0xffffff).into()))
        .child(strong(text, 13., rgb(0xffffff).into()))
}

pub(super) fn empty(glyph: &'static str, text: &'static str, p: Palette) -> Div {
    column()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(13.))
        .py(px(26.))
        .child(tile(glyph, p.muted, p.subtle))
        .child(label(text, 13., p.muted))
}

pub(super) fn bytes(value: u64) -> String {
    let mut value = value as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if value < 1024. || unit == "TB" {
            return if unit == "B" || value >= 100. {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.;
    }
    unreachable!()
}
