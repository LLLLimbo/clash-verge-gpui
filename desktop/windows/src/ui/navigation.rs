use clash_verge_app::{Activity, Command, Layout, MenuIcons, Snapshot};
use gpui::{
    App, AppContext as _, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, img, prelude::FluentBuilder as _, px, svg,
};
use gpui_component::{
    menu::{ContextMenuExt as _, PopupMenuItem},
    tooltip::Tooltip,
};

use super::{
    Page, Workspace,
    style::{Palette, column, icon, label, row, strong},
    traffic,
};
use crate::shell::{Shell, submit};

impl Page {
    const MENU: [Self; 8] = [
        Self::Home,
        Self::Proxies,
        Self::Profiles,
        Self::Connections,
        Self::Rules,
        Self::Logs,
        Self::Tests,
        Self::Settings,
    ];

    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Home => "首页",
            Self::Network => "网络设置",
            Self::Proxies => "代理组",
            Self::Profiles => "订阅",
            Self::Rules => "规则",
            Self::Connections => "连接",
            Self::Logs => "日志",
            Self::Tests => "解锁测试",
            Self::Settings => "设置",
        }
    }

    const fn menu(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Home => ("首 页", "home", "home"),
            Self::Proxies => ("代 理", "wifi", "proxies"),
            Self::Profiles => ("订 阅", "server", "profiles"),
            Self::Connections => ("连 接", "globe", "connections"),
            Self::Rules => ("规 则", "route", "rules"),
            Self::Logs => ("日 志", "subject", "logs"),
            Self::Tests => ("测 试", "lock-open", "unlock"),
            Self::Network | Self::Settings => ("设 置", "settings", "settings"),
        }
    }

    pub(super) const fn activity(self) -> Activity {
        match self {
            Self::Connections => Activity::Connections,
            Self::Logs => Activity::Logs,
            Self::Home => Activity::Dashboard,
            _ => Activity::Sidebar,
        }
    }
}

fn order(layout: Layout) -> [u8; 8] {
    let mut sorted = layout.order;
    sorted.sort_unstable();
    let normal = Layout::default().order;
    if sorted == normal { layout.order } else { normal }
}

pub(super) fn set_layout(cx: &mut App, change: impl FnOnce(&mut Layout)) {
    let state = &cx.global::<Shell>().state;
    let mut layout = state.layout;
    change(&mut layout);
    if layout != state.layout {
        submit(state.generation, Command::SetLayout(layout), cx);
    }
}

#[derive(Clone, Copy)]
struct DragPage(Page);

impl Render for DragPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = super::style::palette(cx);
        row()
            .bg(p.chrome)
            .rounded(px(8.))
            .gap(px(12.))
            .p(px(10.))
            .border_1()
            .border_color(p.blue)
            .child(icon(self.0.menu().1, 24., p.blue))
            .child(strong(self.0.menu().0, 16., p.text))
    }
}

impl Workspace {
    fn nav_item(
        &self,
        page: Page,
        compact: bool,
        icons: MenuIcons,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (name, glyph, key) = page.menu();
        let glyph = if icons == MenuIcons::Classic {
            [
                "classic-home",
                "classic-wifi",
                "classic-server",
                "classic-globe",
                "classic-route",
                "classic-subject",
                "classic-lock",
                "classic-settings",
            ][page as usize]
        } else {
            glyph
        };
        let selected = self.page == page || (self.page == Page::Network && page == Page::Settings);
        let color = icons == MenuIcons::Colorful;
        let show = compact || icons != MenuIcons::Hidden;
        let mut item = row()
            .id(("nav", page as usize))
            .h(px(if self.short {
                46.
            } else if compact {
                52.
            } else {
                48.
            }))
            .w_full()
            .flex_shrink_0()
            .rounded(px(if compact { 12. } else { 8. }))
            .justify_center()
            .cursor_pointer()
            .when(selected, |el| el.bg(p.active))
            .when(!selected, |el| el.hover(move |el| el.bg(p.text.opacity(0.05))))
            .when(!compact && show, |el| el.px(px(8.)))
            .when(!compact && show && !color, |el| el.pl(px(14.)))
            .when(compact, |el| {
                el.tooltip(move |w, cx| Tooltip::new(page.title()).build(w, cx))
            })
            .when(!self.reordering, |el| {
                el.on_click(cx.listener(move |this, _, window, cx| this.navigate(page, window, cx)))
            });
        if show {
            if color {
                item = item.child(img(format!("verge/nav-{key}.svg")).size(px(36.)).flex_shrink_0());
            } else {
                item = item.child(icon(glyph, 24., p.text));
            }
        }
        if !compact {
            item = item.child(
                row()
                    .flex_1()
                    .justify_center()
                    .when(color, |line| line.pr(px(30.)))
                    .child(label(name, 16., p.text).font_weight(FontWeight::BOLD)),
            );
        }
        if self.reordering {
            item = item
                .on_drag(DragPage(page), |from, _, _, cx| cx.new(|_| *from))
                .drag_over::<DragPage>(move |el, _, _, _| el.bg(p.pale).border_t_2().border_color(p.blue))
                .on_drop(move |from: &DragPage, _, cx| {
                    set_layout(cx, |layout| {
                        let mut items = order(*layout);
                        let pos = |value: Page| {
                            items
                                .iter()
                                .position(|&i| Page::MENU[i as usize] == value)
                                .expect("menu item")
                        };
                        let (start, end) = (pos(from.0), pos(page));
                        if start < end {
                            items[start..=end].rotate_left(1);
                        } else {
                            items[end..=start].rotate_right(1);
                        }
                        layout.order = items;
                    });
                });
        }
        item
    }

    pub(super) fn sidebar(&self, state: &Snapshot, compact: bool, p: Palette, cx: &Context<Self>) -> Div {
        let layout = state.layout;
        let reordering = self.reordering;
        let weak = cx.weak_entity();
        let nav = column()
            .id("menu")
            .w_full()
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .px(px(10.))
            .pt(px(8.))
            .pb(px(6.))
            .gap(px(if self.short {
                4.
            } else if compact {
                12.
            } else {
                8.
            }))
            .children(order(layout).map(|id| self.nav_item(Page::MENU[id as usize], compact, layout.icons, p, cx)))
            .context_menu(move |menu, _, _| {
                let owner = weak.clone();
                menu.item(
                    PopupMenuItem::new(if layout.collapsed {
                        "展开导航栏"
                    } else {
                        "收起导航栏"
                    })
                    .on_click(|_, _, cx| set_layout(cx, |layout| layout.collapsed = !layout.collapsed)),
                )
                .item(
                    PopupMenuItem::new(if reordering {
                        "锁定菜单排序"
                    } else {
                        "解锁菜单排序"
                    })
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.reordering = !this.reordering;
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new("恢复默认排序")
                        .disabled(layout.order == Layout::default().order)
                        .on_click(|_, _, cx| set_layout(cx, |layout| layout.order = Layout::default().order)),
                )
            });
        column()
            .w(px(if compact { 72. } else { 200. }))
            .flex_shrink_0()
            .h_full()
            .bg(p.chrome)
            .pb(px(8.))
            .when(!compact, |el| el.border_r_1().border_color(p.divider))
            .child(
                row()
                    .w_full()
                    .h(px(68.))
                    .flex_shrink_0()
                    .gap(px(5.))
                    .when(compact, |el| el.justify_center())
                    .when(!compact, |el| el.pl(px(17.)))
                    .child(icon("cat", 36., p.text))
                    .when(!compact, |el| {
                        el.child(
                            svg()
                                .path("verge/wordmark.svg")
                                .w(px(117.))
                                .h(px(27.))
                                .text_color(p.text),
                        )
                    }),
            )
            .when(reordering, |el| {
                el.child(
                    row()
                        .id("lock-nav")
                        .mx(px(10.))
                        .h(px(28.))
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(p.secondary)
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reordering = false;
                            cx.notify();
                        }))
                        .child(strong(if compact { "锁定" } else { "菜单排序模式" }, 12., p.text)),
                )
            })
            .child(nav)
            .when(!compact && !self.short, |el| el.child(traffic::sidebar(state, p)))
    }
}
