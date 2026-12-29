use clash_verge_app::{Check, Command, SITES, Snapshot, Status};
use gpui::{
    Context, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{scroll::ScrollableElement as _, tooltip::Tooltip};

use super::{
    Workspace,
    home::card,
    style::{Palette, badge, column, icon, label, outlined, panel, row, strong},
};
use crate::shell::submit;

fn result(status: &str, p: Palette) -> (&str, &'static str, Hsla) {
    match status {
        "Yes" => ("支持", "circle-check", p.green),
        "No" => ("不支持", "circle-x", p.danger),
        "Pending" => ("待检测", "timer", p.muted),
        "Failed" => ("测试失败", "circle-x", p.danger),
        "Risky" => ("存疑", "circle-help", p.secondary),
        "Completed" => ("检测完成", "circle-check", p.green),
        "Disallowed ISP" => ("不允许的 ISP", "circle-x", p.danger),
        "Originals Only" => ("仅限原创", "info", p.secondary),
        "No (IP Banned By Disney+)" => ("不支持", "circle-x", p.danger),
        "Unsupported Country/Region" => ("不支持的国家或地区", "circle-x", p.danger),
        "Failed (Network Connection)" => ("网络连接失败", "circle-x", p.danger),
        other => (other, "info", p.blue),
    }
}

fn check_button(check: Check, state: &Snapshot, p: Palette, cx: &Context<Workspace>) -> Div {
    if state.mixed_port == 0 {
        return row().child(
            outlined(
                (
                    "diagnostic-port",
                    match check {
                        Check::Media(_) => 0usize,
                        Check::Sites(_) => 1,
                        Check::Ip => 2,
                    },
                ),
                "端口设置",
                p,
            )
            .child(icon("settings", 17., p.blue))
            .on_click(cx.listener(|this, _, window, cx| this.open_port(window, cx))),
        );
    }
    if state.status != Status::Running {
        return row().child(label("内核未启动", 13., p.muted));
    }
    let generation = state.generation;
    let busy = state.diagnostics.running.is_some();
    let text = if busy {
        "停止测试"
    } else if check == Check::Ip {
        "查询"
    } else {
        "测试全部"
    };
    row().child(
        outlined(
            (
                "check",
                match check {
                    Check::Media(_) => 0usize,
                    Check::Sites(_) => 1,
                    Check::Ip => 2,
                },
            ),
            text,
            p,
        )
        .child(icon(if busy { "x" } else { "refresh-cw" }, 18., p.blue))
        .on_click(move |_, _, cx| {
            submit(
                generation,
                if busy {
                    Command::CancelCheck
                } else {
                    Command::Check(check)
                },
                cx,
            )
        }),
    )
}

impl Workspace {
    pub(super) fn test_tools(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        check_button(Check::Media(None), state, p, cx)
    }

    pub(super) fn tests(&self, state: &Snapshot, width: f32, p: Palette) -> impl IntoElement + use<> {
        let columns = if self.wide {
            3
        } else if width > 450. {
            2
        } else {
            1
        };
        let generation = state.generation;
        let report = &state.diagnostics;
        let can_run = state.status == Status::Running && state.mixed_port != 0 && report.running.is_none();
        let rows = (0..report.media.len().div_ceil(columns)).map(|r| {
            row()
                .gap(px(12.))
                .w_full()
                .items_stretch()
                .flex_shrink_0()
                .children((0..columns).map(|col| {
                    let i = r * columns + col;
                    let Some(item) = report.media.get(i) else {
                        return column().flex_1();
                    };
                    let working = matches!(report.running, Some(Check::Media(index)) if index.is_none_or(|v|v==i))
                        && item.status == "Pending";
                    let (text, glyph, color) = if working {
                        ("检测中…", "pending", p.blue)
                    } else {
                        result(&item.status, p)
                    };
                    let name = item.name.clone();
                    panel(p)
                        .min_w_0()
                        .flex_1()
                        .border_1()
                        .border_l_4()
                        .border_color(color.opacity(0.65))
                        .child(
                            column()
                                .px(px(10.))
                                .pt(px(9.))
                                .pb(px(10.))
                                .gap(px(4.))
                                .child(
                                    row()
                                        .gap(px(4.))
                                        .h(px(33.))
                                        .child(strong(name.clone(), 15., p.text).min_w_0().flex_1().truncate())
                                        .child(
                                            row()
                                                .id(("test", i))
                                                .size(px(32.))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(p.blue.opacity(0.5))
                                                .flex_shrink_0()
                                                .justify_center()
                                                .tooltip(move |w, cx| Tooltip::new(format!("测试 {name}")).build(w, cx))
                                                .when(can_run, |el| {
                                                    el.cursor_pointer().hover(move |e| e.bg(p.pale)).on_click(
                                                        move |_, _, cx| {
                                                            submit(
                                                                generation,
                                                                Command::Check(Check::Media(Some(i))),
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                })
                                                .when(!can_run, |el| el.opacity(0.45))
                                                .child(icon("refresh-cw", 22., p.blue)),
                                        ),
                                )
                                .child(
                                    row()
                                        .h(px(25.))
                                        .gap(px(7.))
                                        .child(
                                            row()
                                                .px(px(8.))
                                                .h(px(24.))
                                                .gap(px(4.))
                                                .rounded_full()
                                                .bg(color.opacity(0.14))
                                                .child(icon(glyph, 16., color))
                                                .child(label(text.to_owned(), 12., color).truncate()),
                                        )
                                        .when_some(item.region.as_ref(), |line, region| {
                                            line.child(badge(region.clone(), p.blue, p.pale))
                                        }),
                                ),
                        )
                        .child(
                            label(item.check_time.as_deref().unwrap_or("—").to_owned(), 11., p.muted)
                                .text_right()
                                .mx(px(10.))
                                .border_t_1()
                                .border_color(p.divider)
                                .py(px(2.)),
                        )
                }))
        });
        column()
            .id("media-checks")
            .size_full()
            .gap(px(12.))
            .pr(px(6.))
            .when(state.mixed_port == 0, |area| {
                area.child(
                    row()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(icon("info", 17., p.blue))
                        .child(label(
                            "开启混合代理端口后，即可通过当前配置测试服务可用性",
                            13.,
                            p.muted,
                        )),
                )
            })
            .children(rows)
            .overflow_y_scrollbar()
    }

    pub(super) fn web_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        card(
            "网站测试",
            "check-network",
            p.green,
            Some(check_button(Check::Sites(None), state, p, cx)),
            p,
        )
        .child(column().gap(px(8.)).p(px(16.)).children((0..2).map(|r| {
            row().gap(px(8.)).children((r * 2..r * 2 + 2).map(|i| {
                let name = SITES[i].0;
                let busy = matches!(state.diagnostics.running,Some(Check::Sites(index)) if index.is_none_or(|n|n==i));
                let (text, color) = match state.diagnostics.sites[i] {
                    Some(0) => ("连接失败".to_owned(), p.danger),
                    Some(value) => (format!("{value} ms"), p.green),
                    None if busy => ("测试中…".to_owned(), p.blue),
                    None if state.mixed_port == 0 => ("待开启端口".to_owned(), p.muted),
                    None if state.status != Status::Running => ("内核未启动".to_owned(), p.muted),
                    None => ("点击测试".to_owned(), p.muted),
                };
                row()
                    .id(("site", i))
                    .flex_1()
                    .min_w_0()
                    .px(px(10.))
                    .gap(px(9.))
                    .rounded(px(6.))
                    .h(px(58.))
                    .border_1()
                    .border_color(p.border)
                    .when(state.mixed_port == 0, |el| {
                        el.cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.open_port(window, cx)))
                    })
                    .when(
                        state.mixed_port != 0 && state.status == Status::Running && state.diagnostics.running.is_none(),
                        |el| {
                            el.cursor_pointer()
                                .hover(move |e| e.bg(p.pale))
                                .on_click(move |_, _, cx| submit(generation, Command::Check(Check::Sites(Some(i))), cx))
                        },
                    )
                    .child(if p.dark && i < 2 {
                        icon(if i == 0 { "site-apple" } else { "site-github" }, 24., p.text).into_any_element()
                    } else {
                        img(format!("verge/site-{}.svg", name.to_lowercase()))
                            .size(px(24.))
                            .flex_shrink_0()
                            .into_any_element()
                    })
                    .child(
                        column()
                            .min_w_0()
                            .child(strong(name, 14., p.text).truncate())
                            .child(label(text, 11., color)),
                    )
            }))
        })))
    }

    pub(super) fn ip_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let description = if state.diagnostics.running == Some(Check::Ip) {
            "正在查询…"
        } else if state.diagnostics.ip_failed {
            "查询失败，请检查代理连接"
        } else if state.mixed_port == 0 {
            "请开启混合代理端口"
        } else {
            "点击查询出口 IP"
        };
        card(
            "IP 信息",
            "map",
            p.secondary,
            Some(check_button(Check::Ip, state, p, cx)),
            p,
        )
        .child(
            column()
                .p(px(16.))
                .flex_1()
                .min_h(px(150.))
                .justify_center()
                .gap(px(8.))
                .map(|content| {
                    if let Some(ip) = &state.diagnostics.ip {
                        content
                            .child(strong(ip.ip.to_string(), 17., p.text).truncate())
                            .child(
                                label(format!("{}  {}  {}", ip.country, ip.region, ip.city), 14., p.muted).truncate(),
                            )
                            .child(label(ip.organization.clone(), 13., p.muted).truncate())
                    } else {
                        content
                            .items_center()
                            .child(icon("globe", 33., p.muted))
                            .child(label(description, 13., p.muted))
                            .when(state.mixed_port != 0, |area| {
                                area.child(label("api.ip.sb", 11., p.muted))
                            })
                    }
                }),
        )
    }
}
