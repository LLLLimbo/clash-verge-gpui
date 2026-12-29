use chrono::{DateTime, Local};
use clash_verge_app::{Command, Mode, ProxyMode, Snapshot, Status, can_select, member_name};
use clash_verge_proxy_view::{ProxyGroupView, ProxyMemberRef, ProxyViewV1};
use gpui::{
    Context, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, prelude::FluentBuilder as _, px, relative, rgb,
};
use gpui_component::scroll::ScrollableElement as _;

use super::{
    Page, Workspace,
    picker::{self, Field},
    settings::toggle,
    style::{Palette, action, bytes, column, icon, label, outlined, panel, row, strong},
};
use crate::shell::{MODES, Shell, status_text, submit};

pub(super) const TITLES: [&str; 9] = [
    "订阅卡",
    "当前代理卡",
    "网络设置卡",
    "代理模式卡",
    "流量统计卡",
    "网站测试卡",
    "IP 信息卡",
    "Clash 信息卡",
    "系统信息卡",
];

pub(super) fn date(value: Option<u64>, pattern: &str) -> String {
    value
        .filter(|n| *n > 0)
        .and_then(|n| i64::try_from(n).ok())
        .and_then(|n| DateTime::from_timestamp(n, 0))
        .map_or_else(
            || "—".to_owned(),
            |t| t.with_timezone(&Local).format(pattern).to_string(),
        )
}

pub(super) fn progress(used: u64, total: u64, p: Palette) -> Div {
    let fraction = if total == 0 {
        0.
    } else {
        (used as f32 / total as f32).clamp(0., 1.)
    };
    column()
        .gap(px(5.))
        .child(label(
            if total > 0 {
                format!("{:.0}%", fraction * 100.)
            } else {
                "—".to_owned()
            },
            12.,
            p.muted,
        ))
        .child(
            row()
                .rounded_full()
                .w_full()
                .h(px(8.))
                .bg(p.blue.opacity(0.12))
                .overflow_hidden()
                .child(row().h_full().w(relative(fraction)).bg(p.blue)),
        )
}

pub(super) fn card(title: impl Into<String>, glyph: &'static str, color: Hsla, tools: Option<Div>, p: Palette) -> Div {
    let text = title.into();
    panel(p).min_w_0().flex_1().child(
        row()
            .h(px(55.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(12.))
            .border_b_1()
            .border_color(p.border)
            .child(
                row()
                    .size(px(38.))
                    .flex_shrink_0()
                    .justify_center()
                    .bg(color.opacity(0.12))
                    .rounded(px(6.))
                    .child(icon(glyph, 24., color)),
            )
            .child(strong(text, 17., p.text).flex_1().min_w_0().truncate())
            .children(tools),
    )
}

fn detail(glyph: &'static str, key: &'static str, value: String, p: Palette) -> Div {
    row()
        .gap(px(8.))
        .min_w_0()
        .h(px(27.))
        .child(icon(glyph, 20., p.text.opacity(if p.dark { 0.98 } else { 0.72 })))
        .child(
            label(format!("{key}：{value}"), 14., p.muted)
                .truncate()
                .min_w_0()
                .flex_1(),
        )
}

fn inner() -> Div {
    column().w_full().flex_1().p(px(16.)).min_w_0()
}

pub(super) fn latency(delay: u16, p: Palette) -> Div {
    let color = match delay {
        0 => p.danger,
        1..=200 => rgb(0x66bb6a).into(),
        201..=500 => rgb(0xffb74d).into(),
        _ => p.danger,
    };
    label(
        if delay == 0 {
            "超时".to_owned()
        } else {
            delay.to_string()
        },
        12.,
        rgb(0x121212).into(),
    )
    .px(px(9.))
    .py(px(2.))
    .bg(color)
    .rounded_full()
    .flex_shrink_0()
}

fn node_summary(state: &Snapshot, view: &ProxyViewV1, group: &ProxyGroupView, p: Palette) -> Div {
    let name = if state.mode == Mode::Direct {
        "DIRECT"
    } else {
        group.now.as_deref().unwrap_or("暂无节点")
    };
    let member = group.members.iter().find(|m| member_name(m) == name);
    let node = match member {
        Some(ProxyMemberRef::Node { record_id, .. }) => view.records.get(record_id),
        _ => None,
    };
    let kind = node.map_or(if name == "DIRECT" { "Direct" } else { "代理组" }, |item| {
        item.proxy_type.as_str()
    });
    let delay = member
        .and_then(|m| picker::delay(state, view, &group.name, m))
        .filter(|_| state.mode != Mode::Direct);
    let mut line = row().gap(px(7.)).child(label(kind.to_owned(), 12., p.muted).truncate());
    if let Some(node) = node {
        let caps = &node.capabilities;
        for (enabled, name) in [
            (caps.udp, "UDP"),
            (caps.tfo, "TFO"),
            (caps.xudp, "XUDP"),
            (caps.mptcp, "MPTCP"),
            (caps.smux, "SMUX"),
        ] {
            if enabled {
                line = line.child(
                    label(name, 11., p.text)
                        .border_1()
                        .border_color(p.outline)
                        .px(px(7.))
                        .rounded_full(),
                );
            }
        }
    }
    row()
        .h(px(66.))
        .flex_shrink_0()
        .px(px(9.))
        .gap(px(8.))
        .border_1()
        .border_color(p.blue.opacity(0.16))
        .bg(p.blue.opacity(0.035))
        .rounded(px(4.))
        .child(
            column()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap(px(3.))
                .child(strong(name.to_owned(), 15., p.text).truncate())
                .child(line),
        )
        .when_some(delay, |line, d| line.child(latency(d, p)))
}

pub(super) fn visible_groups(view: &ProxyViewV1, mode: Mode) -> Vec<&ProxyGroupView> {
    let mut groups: Vec<_> = view.groups.iter().filter(|g| g.hidden != Some(true)).collect();
    if (mode == Mode::Global || groups.is_empty())
        && let Some(global) = view.global.as_ref()
    {
        groups.insert(0, global);
    }
    groups
}

impl Workspace {
    pub(super) fn home(
        &self,
        state: &Snapshot,
        _width: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut blocks = Vec::new();
        let mut pair = Vec::new();
        let flush = |pair: &mut Vec<Div>, blocks: &mut Vec<Div>| {
            if pair.is_empty() {
                return;
            }
            if self.wide && pair.len() == 1 {
                pair.push(column().flex_1());
            }
            blocks.push(
                row()
                    .w_full()
                    .flex_shrink_0()
                    .items_stretch()
                    .gap(px(12.))
                    .children(std::mem::take(pair)),
            );
        };
        for (index, shown) in state.layout.home.into_iter().enumerate() {
            if !shown {
                continue;
            }
            if index == 4 {
                flush(&mut pair, &mut blocks);
                blocks.push(
                    card("流量统计", "gauge", p.secondary, None, p)
                        .flex_none()
                        .w_full()
                        .child(inner().child(self.chart.stats(state, self.wide, p, cx))),
                );
                continue;
            }
            pair.push(match index {
                0 => self.profile_card(state, p, cx),
                1 => self.proxy_card(state, p, cx),
                2 => self.network_card(state, p, cx),
                3 => mode_card(state, p),
                5 => self.web_card(state, p, cx),
                6 => self.ip_card(state, p, cx),
                7 => self.core_card(state, p, cx),
                _ => self.system_card(state, p, cx),
            });
            if !self.wide || pair.len() == 2 {
                flush(&mut pair, &mut blocks);
            }
        }
        flush(&mut pair, &mut blocks);
        column()
            .id("dashboard")
            .size_full()
            .pr(px(6.))
            .gap(px(12.))
            .pb(px(8.))
            .when(blocks.is_empty(), |area| {
                area.child(super::style::empty("settings", "可在首页设置中选择卡片", p))
            })
            .children(blocks)
            .overflow_y_scrollbar()
    }

    fn jump(page: Page, title: &'static str, glyph: &'static str, p: Palette, cx: &Context<Self>) -> Div {
        row().child(
            outlined(("jump", page as usize), title, p)
                .rounded(px(6.))
                .child(icon(glyph, 18., p.blue))
                .on_click(cx.listener(move |this, _, window, cx| this.navigate(page, window, cx))),
        )
    }

    fn profile_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let profile = state.profile_info.get(state.active);
        let title = state.profiles.get(state.active).map_or("暂无订阅", String::as_str);
        let host = profile.and_then(|r| r.host.as_deref());
        let usage = state.usage;
        let amount = usage.map_or_else(
            || "—".to_owned(),
            |u| {
                format!(
                    "{} / {}",
                    bytes(u.used),
                    if u.total > 0 {
                        bytes(u.total)
                    } else {
                        "不限".to_owned()
                    }
                )
            },
        );
        let expiry = if usage.is_some_and(|u| u.expire == 0) {
            "长期有效".to_owned()
        } else {
            date(usage.map(|u| u.expire), "%Y-%m-%d")
        };
        let (used, total) = usage.map_or((0, 0), |u| (u.used, u.total));
        let generation = state.generation;
        let remote = host.is_some() && cx.global::<Shell>().draft.is_none() && cx.global::<Shell>().pending == 0;
        let source = row()
            .id("profile-source")
            .gap(px(8.))
            .h(px(27.))
            .child(icon("server", 19., p.text.opacity(0.72)))
            .child(label("来自：", 14., p.muted))
            .child(
                label(
                    host.unwrap_or("本地配置").to_owned(),
                    15.,
                    if host.is_some() { p.blue } else { p.muted },
                )
                .min_w_0()
                .truncate(),
            )
            .when(remote, |line| {
                line.child(
                    action("home-update", "refresh-cw", "更新当前订阅", p)
                        .size(px(24.))
                        .on_click(move |_, _, cx| submit(generation, Command::UpdateSubscription, cx)),
                )
            });
        card(
            title,
            "cloud-upload",
            p.blue,
            Some(Self::jump(Page::Profiles, "订 阅", "database", p, cx)),
            p,
        )
        .min_h(px(266.))
        .child(
            inner()
                .justify_between()
                .gap(px(7.))
                .child(source)
                .child(detail(
                    "updated",
                    "更新时间",
                    date(profile.and_then(|v| v.updated), "%Y-%m-%d %H:%M"),
                    p,
                ))
                .child(detail("gauge", "已使用 / 总量", amount, p))
                .child(detail("calendar", "到期时间", expiry, p))
                .child(progress(used, total, p)),
        )
    }

    fn proxy_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let view = state.view.as_deref();
        let selected = view.and_then(|v| self.targets.selected(state, v));
        let direct = state.mode == Mode::Direct;
        let levels = match (view, selected) {
            (Some(view), Some(g)) if !direct => picker::levels(view, g),
            _ => Vec::new(),
        };
        let leaf = levels.last().copied().or(selected);
        let mut tools = row().gap(px(5.));
        let generation = state.generation;
        let testing = state.delay.as_ref().is_some_and(|report| report.running);
        if let Some(g) = leaf.filter(|g| !direct && !g.members.is_empty()) {
            let name = g.name.to_string();
            let url = self.test_url.clone();
            let (glyph, tooltip) = if testing {
                ("x", "取消测试")
            } else {
                ("gauge", "延迟测试")
            };
            tools = tools.child(action("home-delay", glyph, tooltip, p).on_click(move |_, _, cx| {
                let command = if testing {
                    Command::CancelDelay
                } else {
                    Command::MeasureDelay {
                        group: name.clone(),
                        filter: String::new(),
                        url: url.read(cx).value().to_string(),
                    }
                };
                submit(generation, command, cx);
            }));
        }
        let tools = tools
            .child(picker::sort_button(state.layout.node_sort, p))
            .child(Self::jump(Page::Proxies, "代 理", "chevron-right", p, cx));
        let mut header = card("当前节点", "signal", rgb(0x66bb6a).into(), Some(tools), p).min_h(px(266.));
        if let (Some(view), Some(root), Some(leaf)) = (view, selected, leaf) {
            let summary = if state.mode == Mode::Rule {
                self.targets.summary(&root.name)
            } else {
                None
            };
            let entry = Field {
                title: if summary.is_some() { "规则入口" } else { "代理组" },
                value: if direct { "DIRECT" } else { &root.name },
                group: None,
                enabled: state.mode == Mode::Rule,
                summary,
                delay: None,
            };
            let inputs = || row().gap(px(8.)).w_full().min_w_0().h(px(40.)).flex_shrink_0();
            let mut body = inner()
                .gap(px(13.))
                .justify_between()
                .child(node_summary(state, view, leaf, p))
                .child(inputs().child(entry.render(p, cx)));
            let node_field = |g: &ProxyGroupView, last: bool| {
                let name = if direct {
                    "DIRECT"
                } else {
                    g.now.as_deref().unwrap_or("—")
                };
                let delay = if last && !direct {
                    g.members
                        .iter()
                        .find(|m| member_name(m) == name)
                        .and_then(|m| picker::delay(state, view, &g.name, m))
                } else {
                    None
                };
                Field {
                    title: if last { "节点" } else { "代理组" },
                    value: name,
                    group: Some(&g.name),
                    enabled: !direct && can_select(g),
                    summary: None,
                    delay,
                }
                .render(p, cx)
            };
            if levels.len() > 1 {
                body = body.child(inputs().children(levels[..levels.len() - 1].iter().map(|g| node_field(g, false))));
                header = header.min_h(px(319.));
            }
            header = header.child(body.child(inputs().child(node_field(leaf, true))));
        } else {
            header = header.child(super::style::empty("wifi", "暂无激活的代理节点", p));
        }
        header
    }

    fn network_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let settings = &state.network;
        let generation = state.generation;
        let tun = self.show_tun;
        let (active, label_text, command, allowed) = if tun {
            (
                settings.tun,
                "虚拟网卡模式",
                Command::SetTun(!settings.tun),
                settings.can_tun(),
            )
        } else {
            let proxy = settings.proxy != ProxyMode::Off;
            (
                proxy,
                if settings.proxy == ProxyMode::Pac {
                    "系统代理 · PAC"
                } else {
                    "系统代理"
                },
                Command::SetSystemProxy(if proxy { ProxyMode::Off } else { ProxyMode::Manual }),
                settings.can_take_over(),
            )
        };
        let text = match (tun, active) {
            (true, true) => "TUN 模式已启用，应用将通过虚拟网卡访问网络",
            (true, false) if !settings.can_tun() => "TUN 模式需要服务模式或管理员权限",
            (true, false) => "TUN 模式已关闭，适用于特殊应用",
            (false, true) => "系统代理已启用，您的应用将通过代理访问网络",
            (false, false) => "系统代理已关闭，建议大多数用户打开此选项",
        };
        let enabled = state.status == Status::Running && (active || allowed) && cx.global::<Shell>().pending == 0;
        let controls = row().gap(px(8.)).children(
            [
                ("monitor", "系统代理", settings.proxy != ProxyMode::Off),
                ("monitor-tun", "虚拟网卡模式", settings.tun),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (glyph, title, on))| {
                let choice = i == 1;
                let selected = choice == tun;
                let fg = if selected { rgb(0xffffff).into() } else { p.text };
                row()
                    .id(("home-network-tab", i))
                    .relative()
                    .h(px(36.))
                    .min_w_0()
                    .flex_1()
                    .rounded(px(6.))
                    .gap(px(7.))
                    .justify_center()
                    .cursor_pointer()
                    .bg(if selected { p.blue } else { p.subtle })
                    .hover(move |e| {
                        e.bg(if selected {
                            p.blue.opacity(0.92)
                        } else {
                            p.text.opacity(0.08)
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_tun = choice;
                        cx.notify();
                    }))
                    .child(icon(glyph, 20., fg))
                    .child(strong(title, 13., fg))
                    .when(on, |item| {
                        item.child(
                            super::style::dot(if selected { fg } else { p.green })
                                .absolute()
                                .right(px(7.))
                                .top(px(7.)),
                        )
                    })
            }),
        );
        let color = if active { p.green } else { p.muted };
        let mut switch = toggle("overview-switch", active, p);
        if enabled {
            switch = switch.on_click(move |_, _, cx| submit(generation, command.clone(), cx));
        } else {
            switch = switch.opacity(0.5).cursor_default();
        }
        let bar = row().rounded(px(6.)).p(px(8.)).bg(p.blue.opacity(0.04)).child(
            row()
                .w_full()
                .h(px(44.))
                .rounded(px(5.))
                .gap(px(8.))
                .px(px(9.))
                .bg(color.opacity(0.07))
                .child(icon(if active { "play-circle" } else { "stop-circle" }, 26., color))
                .child(strong(label_text, 14., p.text).flex_1().min_w_0().truncate())
                .child(
                    action(
                        "network-details",
                        "settings-fill",
                        "网络设置 · 局域网、系统代理、TUN 和服务",
                        p,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_network(
                            if tun {
                                super::network::Section::Tun
                            } else {
                                super::network::Section::Proxy
                            },
                            window,
                            cx,
                        )
                    })),
                )
                .child(switch),
        );
        let subtitle = if settings.lan.is_some() {
            Some(row().child(icon("network", 21., p.green)))
        } else {
            None
        };
        card("网络设置", "server", p.blue, subtitle, p).min_h(px(233.)).child(
            inner()
                .child(controls)
                .child(pointer(2, tun as usize, 8., p))
                .child(caption(text, p))
                .child(bar.mt(px(8.))),
        )
    }

    fn core_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let online = state.status == Status::Running;
        let port = if online && state.mixed_port > 0 {
            state.mixed_port.to_string()
        } else {
            "已关闭".to_owned()
        };
        let generation = state.generation;
        let action = if online {
            Self::jump(Page::Network, "网 络", "chevron-right", p, cx)
        } else {
            row().child(
                outlined("restart-core", "启动内核", p)
                    .on_click(move |_, _, cx| submit(generation, Command::Restart, cx)),
            )
        };
        card("Clash 信息", "router", p.blue, Some(action), p).child(
            inner()
                .gap(px(9.))
                .child(detail("cpu", "内核版本", state.version.clone(), p))
                .child(detail(
                    "play-circle",
                    "内核状态",
                    status_text(state.status).to_owned(),
                    p,
                ))
                .child(detail("monitor", "混合代理端口", port, p))
                .child(detail(
                    "network",
                    "局域网地址",
                    state
                        .network
                        .lan
                        .as_ref()
                        .map_or_else(|| "已关闭".to_owned(), |lan| lan.endpoint(state.mixed_port).to_string()),
                    p,
                ))
                .child(detail("route", "规则数量", state.rules.len().to_string(), p)),
        )
    }

    fn system_card(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        card(
            "系统信息",
            "laptop",
            p.secondary,
            Some(Self::jump(Page::Settings, "设 置", "chevron-right", p, cx)),
            p,
        )
        .child(
            inner()
                .gap(px(9.))
                .child(detail(
                    "monitor",
                    "操作系统",
                    format!("Windows {}", std::env::consts::ARCH),
                    p,
                ))
                .child(detail(
                    "settings",
                    "运行模式",
                    if state.network.service_mode {
                        "服务模式"
                    } else if state.network.elevated {
                        "管理员模式"
                    } else {
                        "用户模式"
                    }
                    .to_owned(),
                    p,
                ))
                .child(detail(
                    "info",
                    "Verge 版本",
                    concat!("GPUI ", env!("CARGO_PKG_VERSION")).to_owned(),
                    p,
                ))
                .child(detail(
                    "keyboard",
                    "快捷键",
                    if cx.global::<Shell>().shortcut_active() {
                        "Ctrl + Alt + V"
                    } else {
                        "未开启"
                    }
                    .to_owned(),
                    p,
                )),
        )
    }
}

fn pointer(count: usize, selected: usize, height: f32, p: Palette) -> Div {
    row()
        .w_full()
        .h(px(height))
        .gap(px(8.))
        .flex_shrink_0()
        .children((0..count).map(|i| {
            row()
                .h_full()
                .flex_1()
                .justify_center()
                .when(i == selected, |l| l.child(row().h_full().w(px(2.)).bg(p.blue)))
        }))
}

fn caption(text: &'static str, p: Palette) -> Div {
    row()
        .min_h(px(34.))
        .w_full()
        .justify_center()
        .px(px(6.))
        .py(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.blue)
        .bg(p.blue.opacity(0.025))
        .child(label(text, 12., p.muted).text_center().flex_1().min_w_0())
}

fn mode_card(state: &Snapshot, p: Palette) -> Div {
    let generation = state.generation;
    let (selected, text) = match state.mode {
        Mode::Rule => (0, "基于预设规则智能判断流量走向，提供灵活的代理策略"),
        Mode::Global => (1, "所有流量均通过代理服务器，适用于全局代理场景"),
        Mode::Direct => (2, "所有流量不经过代理节点，由 Clash 内核直连目标服务器"),
    };
    let bar = row()
        .gap(px(8.))
        .children(MODES.into_iter().enumerate().map(|(i, (mode, title))| {
            let active = state.mode == mode;
            let fg = if active { rgb(0xffffff).into() } else { p.text };
            row()
                .id(("home-mode", i))
                .flex_1()
                .min_w_0()
                .justify_center()
                .gap(px(8.))
                .rounded(px(6.))
                .h(px(39.))
                .bg(if active { p.blue } else { p.subtle })
                .when(!active && state.status == Status::Running, |el| {
                    el.cursor_pointer()
                        .hover(move |e| e.bg(p.blue.opacity(0.10)))
                        .on_click(move |_, _, cx| submit(generation, Command::SetMode(mode), cx))
                })
                .child(icon(["rule", "global", "direct"][i], 20., fg))
                .child(strong(title, 13., fg))
        }));
    card("代理模式", "router", p.blue, None, p).min_h(px(233.)).child(
        inner()
            .pt(px(24.))
            .child(column().px(px(16.)).child(bar).child(pointer(3, selected, 16., p)))
            .child(caption(text, p)),
    )
}
