use std::sync::Arc;

use clash_verge_app::Snapshot;
use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, px, rgb,
};
use gpui_component::{input::Editor, scroll::ScrollableElement as _};

use super::{
    Overlay, Workspace, home,
    navigation::set_layout,
    style::{Palette, action, column, empty, icon, label, row, strong},
};

impl Workspace {
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.overlay, Some(Overlay::Profile(_))) {
            if cx.global::<crate::shell::Shell>().pending != 0 {
                return;
            }
            cx.global_mut::<crate::shell::Shell>().subscription_error = None;
        }
        self.overlay = None;
        cx.notify();
    }

    pub(super) fn open_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some(overlay);
        window.focus(&self.modal_focus, cx);
        cx.notify();
    }

    pub(super) fn dialog(
        &self,
        state: &Snapshot,
        window: &Window,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let overlay = self.overlay.as_ref()?;
        let (title, width, body) = match overlay {
            Overlay::Profile(form) => (
                if form.index.is_some() {
                    "编辑配置"
                } else {
                    "新建配置"
                },
                510.,
                self.profile_form(form, p, cx).into_any_element(),
            ),
            Overlay::HomeCards(cards) => ("首页设置", 430., self.customize_home(*cards, p, cx).into_any_element()),
            Overlay::Picker(picker) => return Some(self.picker(picker, window, p, cx)),
            Overlay::Columns(draft) => ("列设置", 385., self.column_settings(*draft, p, cx).into_any_element()),
            Overlay::Connection(item) => (
                "连接详情",
                560.,
                super::connections::connection_details(state, item, p).into_any_element(),
            ),
            Overlay::Providers => ("代理集合", 540., providers(state, p)),
            Overlay::Port => ("端口设置", 410., self.port_settings(state, p, cx).into_any_element()),
            Overlay::RuleSets => ("规则集合", 460., rule_sets(state, p)),
            Overlay::Runtime(editor) => (
                "运行配置",
                830.,
                match editor {
                    Some(editor) => column()
                        .flex_1()
                        .min_h_0()
                        .mx(px(14.))
                        .mb(px(14.))
                        .child(Editor::new(editor).readonly(true).h(gpui::relative(1.)))
                        .into_any_element(),
                    None => empty("code", "正在读取配置", p).into_any_element(),
                },
            ),
            Overlay::Notice => (
                "第三方许可",
                640.,
                column()
                    .id("licenses")
                    .min_h_0()
                    .flex_1()
                    .px(px(22.))
                    .pb(px(16.))
                    .child(label(include_str!("../../assets/NOTICE.txt"), 13., p.text))
                    .overflow_y_scrollbar()
                    .into_any_element(),
            ),
        };
        let viewport = window.viewport_size();
        let limit = f32::from(viewport.height) - 52.;
        let size = match overlay {
            Overlay::Profile(form) => {
                if form.remote {
                    354.
                } else {
                    308.
                }
            }
            Overlay::HomeCards(_) => 495.,
            Overlay::Port => 218.,
            Overlay::Connection(_) | Overlay::Columns(_) => 590.,
            Overlay::Runtime(_) => 710.,
            Overlay::Notice => 580.,
            _ => 420.,
        };
        let dialog = column()
            .occlude()
            .id("dialog")
            .track_focus(&self.modal_focus)
            .bg(p.surface)
            .rounded(px(6.))
            .overflow_hidden()
            .h(px(f32::min(size, limit)))
            .w(px(f32::min(width, f32::from(viewport.width) - 50.)))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .h(px(60.))
                    .flex_shrink_0()
                    .justify_between()
                    .px(px(22.))
                    .child(strong(title, 20., p.text))
                    .child(
                        action("close-modal", "x", "关闭", p).on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_dialog(cx);
                        })),
                    ),
            )
            .child(body);
        Some(
            row()
                .id("shade")
                .absolute()
                .inset_0()
                .occlude()
                .justify_center()
                .bg(gpui::Hsla::from(rgb(0)).opacity(0.46))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dismiss_dialog(cx);
                }))
                .child(dialog),
        )
    }

    fn customize_home(&self, cards: [bool; 9], p: Palette, cx: &Context<Self>) -> Div {
        let lines = home::TITLES.into_iter().enumerate().map(|(i, title)| {
            let checked = cards[i];
            row()
                .id(("home-setting", i))
                .h(px(41.))
                .gap(px(12.))
                .px(px(22.))
                .flex_shrink_0()
                .cursor_pointer()
                .hover(move |e| e.bg(p.blue.opacity(0.05)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Overlay::HomeCards(values)) = &mut this.overlay {
                        values[i] = !values[i];
                    }
                    cx.notify();
                }))
                .child(icon(
                    if checked { "square-check" } else { "square" },
                    23.,
                    if checked { p.blue } else { p.muted },
                ))
                .child(label(title, 16., p.text))
        });
        column()
            .min_h_0()
            .flex_1()
            .child(
                column()
                    .id("home-card-options")
                    .min_h_0()
                    .flex_1()
                    .children(lines)
                    .overflow_y_scrollbar(),
            )
            .child(
                row()
                    .px(px(20.))
                    .h(px(57.))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .justify_end()
                    .children(["取消", "保存"].into_iter().enumerate().map(|(i, title)| {
                        row()
                            .id(("home-choice", i))
                            .px(px(14.))
                            .h(px(36.))
                            .cursor_pointer()
                            .rounded(px(4.))
                            .hover(move |e| e.bg(p.blue.opacity(0.08)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i == 1 {
                                    set_layout(cx, |layout| layout.home = cards);
                                }
                                this.dismiss_dialog(cx);
                            }))
                            .child(strong(title, 14., p.blue))
                    })),
            )
    }
}

fn providers(state: &Snapshot, p: Palette) -> AnyElement {
    let Some(view) = state.view.as_ref().filter(|v| !v.providers.is_empty()).map(Arc::clone) else {
        return empty("database", "暂无代理集合", p).into_any_element();
    };
    column()
        .id("provider-list")
        .px(px(20.))
        .flex_1()
        .min_h_0()
        .children(view.providers.iter().map(|item| {
            row()
                .h(px(54.))
                .flex_shrink_0()
                .gap(px(12.))
                .border_b_1()
                .border_color(p.border)
                .child(icon("database", 21., p.blue))
                .child(strong(item.name.to_string(), 15., p.text).flex_1().truncate())
                .child(label(format!("{} 个节点", item.proxy_record_ids.len()), 13., p.muted))
        }))
        .overflow_y_scrollbar()
        .into_any_element()
}

fn rule_sets(state: &Snapshot, p: Palette) -> AnyElement {
    let mut groups = std::collections::BTreeMap::<&str, usize>::new();
    for rule in state
        .rules
        .iter()
        .filter(|r| r.kind == "RuleSet" || r.kind == "RULE-SET")
    {
        *groups.entry(&rule.payload).or_default() += 1;
    }
    if groups.is_empty() {
        return empty("route", "暂无规则集", p).into_any_element();
    }
    column()
        .id("rule-sets")
        .px(px(20.))
        .flex_1()
        .min_h_0()
        .children(groups.into_iter().map(|(name, count)| {
            row()
                .h(px(46.))
                .gap(px(8.))
                .flex_shrink_0()
                .child(label(name.to_owned(), 14., p.text).flex_1().truncate())
                .child(label(format!("引用 {count} 次"), 13., p.muted))
        }))
        .overflow_y_scrollbar()
        .into_any_element()
}
