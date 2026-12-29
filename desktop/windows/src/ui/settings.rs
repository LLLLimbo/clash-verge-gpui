use clash_verge_app::{Command, DEFAULT_PORT, MenuIcons, ProxyMode, ServiceStatus, Snapshot, Status};
use gpui::{
    App, ClipboardItem, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::{input::Input, scroll::ScrollableElement as _};

use super::{
    Overlay, Page, Workspace,
    navigation::set_layout,
    network::Section,
    style::{Palette, action, button, column, empty, icon, label, outlined, panel, row, solid, strong},
};
use crate::shell::{Shell, request_quit, status_text, submit};

fn section(
    title: &'static str,
    entries: impl IntoIterator<Item = (&'static str, Div)>,
    query: &str,
    p: Palette,
) -> Option<Div> {
    let keep = title.to_lowercase().contains(query);
    let mut entries = entries
        .into_iter()
        .filter(|(name, _)| keep || name.to_lowercase().contains(query))
        .peekable();
    entries.peek()?;
    Some(
        panel(p)
            .flex_shrink_0()
            .pt(px(4.))
            .pb(px(8.))
            .child(
                strong(title, 16., p.text)
                    .font_weight(FontWeight::BOLD)
                    .px(px(16.))
                    .line_height(px(48.)),
            )
            .children(entries.map(|(_, view)| view)),
    )
}

fn item(title: &'static str, p: Palette) -> Div {
    row()
        .min_h(px(46.))
        .py(px(5.))
        .px(px(16.))
        .gap(px(7.))
        .flex_shrink_0()
        .hover(move |r| r.bg(p.text.opacity(0.04)))
        .child(label(title, 14., p.text).flex_1().min_w_0().truncate())
}

fn pref(id: &'static str, title: &'static str, p: Palette) -> gpui::Stateful<Div> {
    item(title, p).id(id).cursor_pointer()
}

fn choice(id: &'static str, values: &[&'static str], current: usize, select: fn(usize, &mut App), p: Palette) -> Div {
    row()
        .rounded(px(5.))
        .bg(p.subtle)
        .p(px(3.))
        .gap(px(2.))
        .flex_shrink_0()
        .children(values.iter().enumerate().map(|(i, &title)| {
            let active = i == current;
            row()
                .id((id, i))
                .px(px(9.))
                .h(px(26.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(active, |item| item.bg(p.surface).shadow_sm())
                .when(!active, |item| item.hover(move |s| s.bg(p.border)))
                .child(label(title, 13., if active { p.blue } else { p.text }))
                .on_click(move |_, _, cx| {
                    if !active {
                        select(i, cx)
                    }
                })
        }))
}

impl Workspace {
    pub(super) fn settings(
        &self,
        state: &Snapshot,
        _width: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let query = self.query(cx);
        let generation = state.generation;
        let port = state.mixed_port;
        let shortcut = state.shortcut;
        let layout = state.layout;
        let dark = state.dark;
        let follow = state.follow_parent;
        let close = state.close_previous;
        let network = &state.network;
        let running = state.status == Status::Running;
        let idle = cx.global::<Shell>().pending == 0 && state.status != Status::Starting;
        let proxy = network.proxy != ProxyMode::Off;
        let tun = network.tun;
        let service = network.service_mode;
        let arrow = || icon("chevron-right", 23., p.text);
        let gear = |key: &'static str, title: &'static str, section: Section| {
            action(key, "settings", title, p)
                .on_click(cx.listener(move |this, _, window, cx| this.open_network(section, window, cx)))
        };
        let switch = |id: &'static str, on: bool, allowed: bool, cmd: Command| {
            toggle(id, on, p)
                .when(!idle || !allowed, |item| item.opacity(0.45).cursor_default())
                .when(idle && allowed, |item| {
                    item.on_click(move |_, _, cx| submit(generation, cmd.clone(), cx))
                })
        };
        let system = section(
            "系统设置",
            [
                (
                    "虚拟网卡模式 tun 虚拟网卡 路由 mtu",
                    item("虚拟网卡模式", p)
                        .child(gear("open-tun", "虚拟网卡设置", Section::Tun))
                        .child(switch(
                            "switch-tun",
                            tun,
                            tun || running && network.can_tun(),
                            Command::SetTun(!tun),
                        )),
                ),
                (
                    "系统代理 pac 手动 绕过",
                    item("系统代理", p)
                        .when(network.proxy == ProxyMode::Pac, |line| {
                            line.child(label("PAC", 13., p.muted))
                        })
                        .child(gear("open-proxy", "系统代理设置", Section::Proxy))
                        .child(switch(
                            "switch-proxy",
                            proxy,
                            proxy || running && network.can_take_over(),
                            Command::SetSystemProxy(if proxy { ProxyMode::Off } else { ProxyMode::Manual }),
                        )),
                ),
                (
                    "服务模式 安装 卸载 修复",
                    item("服务模式", p)
                        .when(network.service == ServiceStatus::Missing, |line| {
                            line.child(label("未安装", 13., p.muted))
                        })
                        .child(gear("open-service", "管理服务", Section::Service))
                        .child(switch(
                            "switch-service",
                            service,
                            service || network.service == ServiceStatus::Running,
                            Command::SetServiceMode(!service),
                        )),
                ),
                (
                    "网络设置 恢复",
                    row().child(
                        pref("open-network", "网络设置", p)
                            .flex_1()
                            .child(arrow())
                            .on_click(cx.listener(|this, _, window, cx| this.navigate(Page::Network, window, cx))),
                    ),
                ),
            ],
            &query,
            p,
        );
        let lan_switch = self.lan_switch(state, !idle, p, cx);
        let clash = section(
            "Clash 设置",
            [
                (
                    "局域网连接 lan 网卡",
                    item("局域网连接", p)
                        .when_some(network.lan.as_ref(), |line, lan| {
                            line.child(label(lan.name.clone(), 12., p.muted).max_w(px(72.)).truncate())
                        })
                        .child(gear("open-lan", "局域网设置", Section::Lan))
                        .child(lan_switch),
                ),
                (
                    "dns 覆写 解析",
                    row().child(
                        pref("open-dns", "DNS 覆写", p)
                            .flex_1()
                            .child(arrow())
                            .on_click(cx.listener(|this, _, window, cx| this.open_network(Section::Tun, window, cx))),
                    ),
                ),
                (
                    "端口设置 混合代理端口 socks http",
                    row().child(
                        pref("open-port", "端口设置", p)
                            .flex_1()
                            .child(label(
                                if port == 0 {
                                    "未开启".to_owned()
                                } else {
                                    port.to_string()
                                },
                                13.,
                                p.muted,
                            ))
                            .child(arrow())
                            .on_click(cx.listener(|this, _, window, cx| this.open_port(window, cx))),
                    ),
                ),
                (
                    "代理组 联动父代理组",
                    item("联动父代理组", p).child(switch(
                        "follow-parent",
                        follow,
                        true,
                        Command::FollowParent(!follow),
                    )),
                ),
                (
                    "断开旧节点连接 切换",
                    item("断开旧节点连接", p).child(switch(
                        "close-previous",
                        close,
                        true,
                        Command::ClosePrevious(!close),
                    )),
                ),
                (
                    "clash 内核 mihomo 重启 停止",
                    item("Clash 内核", p)
                        .child(
                            label(
                                if running {
                                    state.version.clone()
                                } else {
                                    status_text(state.status).to_owned()
                                },
                                13.,
                                p.muted,
                            )
                            .truncate(),
                        )
                        .when(running, |line| {
                            line.child(
                                action("stop", "stop-circle", "停止内核", p)
                                    .on_click(move |_, _, cx| submit(generation, Command::Stop, cx)),
                            )
                        })
                        .child(
                            action(
                                "restart",
                                "refresh-cw",
                                if running { "重启内核" } else { "启动内核" },
                                p,
                            )
                            .on_click(move |_, _, cx| submit(generation, Command::Restart, cx)),
                        ),
                ),
            ],
            &query,
            p,
        );
        let dir = cx.global::<Shell>().data_dir.clone();
        let shortcut_label = if shortcut && !cx.global::<Shell>().shortcut_active() {
            "未生效"
        } else {
            "Ctrl + Alt + V"
        };
        let basic =
            section(
                "Verge 基础设置",
                [
                    (
                        "主题模式 外观 配色 深色 浅色 跟随系统",
                        item("主题模式", p).child(choice(
                            "theme",
                            &["浅色", "深色", "跟随系统"],
                            if layout.follow_system { 2 } else { usize::from(dark) },
                            |i, cx| {
                                if i == 2 {
                                    set_layout(cx, |l| l.follow_system = true);
                                } else {
                                    submit(cx.global::<Shell>().state.generation, Command::SetDark(i == 1), cx)
                                }
                            },
                            p,
                        )),
                    ),
                    (
                        "界面设置 首页卡片",
                        row().child(pref("home-settings", "首页设置", p).flex_1().child(arrow()).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.open_overlay(Overlay::HomeCards(layout.home), window, cx)
                            }),
                        )),
                    ),
                    (
                        "导航栏图标 菜单 经典 线框 彩色 隐藏",
                        item("导航栏图标", p).child(choice(
                            "icons",
                            &["经典", "线框", "彩色", "隐藏"],
                            layout.icons as usize,
                            |i, cx| {
                                set_layout(cx, |layout| {
                                    layout.icons = [
                                        MenuIcons::Classic,
                                        MenuIcons::Monochrome,
                                        MenuIcons::Colorful,
                                        MenuIcons::Hidden,
                                    ][i]
                                })
                            },
                            p,
                        )),
                    ),
                    (
                        "代理组图标",
                        item("代理组图标", p).child(
                            toggle("group-icons", layout.group_icons, p)
                                .on_click(|_, _, cx| set_layout(cx, |l| l.group_icons = !l.group_icons)),
                        ),
                    ),
                    (
                        "代理节点列数 布局 自动",
                        item("节点列数", p).child(choice(
                            "node-columns",
                            &["自动", "1", "2", "3", "4", "5"],
                            layout.node_columns.min(5) as usize,
                            |i, cx| set_layout(cx, |l| l.node_columns = i as u8),
                            p,
                        )),
                    ),
                    (
                        "收起导航栏 折叠 侧栏",
                        item("收起导航栏", p).child(
                            toggle("compact", layout.collapsed, p)
                                .on_click(|_, _, cx| set_layout(cx, |l| l.collapsed = !l.collapsed)),
                        ),
                    ),
                    (
                        "显示流量图",
                        item("显示流量图", p).child(
                            toggle("graph", layout.graph, p)
                                .on_click(|_, _, cx| set_layout(cx, |l| l.graph = !l.graph)),
                        ),
                    ),
                    (
                        "平滑曲线",
                        item("平滑曲线", p).child(
                            toggle("smooth", layout.smooth, p)
                                .on_click(|_, _, cx| set_layout(cx, |l| l.smooth = !l.smooth)),
                        ),
                    ),
                    (
                        "显示内存占用",
                        item("显示内存占用", p).child(
                            toggle("memory", layout.memory, p)
                                .on_click(|_, _, cx| set_layout(cx, |l| l.memory = !l.memory)),
                        ),
                    ),
                    (
                        "全局快捷键 热键设置",
                        item("全局快捷键", p)
                            .child(label(shortcut_label, 13., p.muted))
                            .child(switch("shortcut", shortcut, true, Command::SetShortcut(!shortcut))),
                    ),
                ],
                &query,
                p,
            );
        let advanced =
            section(
                "Verge 高级设置",
                [
                    (
                        "当前配置 编辑配置 yaml",
                        row().child(pref("active-profile", "当前配置", p).flex_1().child(arrow()).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.navigate(Page::Profiles, window, cx);
                                this.editing_profile = true;
                                cx.notify();
                            }),
                        )),
                    ),
                    (
                        "配置目录 数据目录 路径",
                        item("配置目录", p)
                            .child(action("copy-dir", "copy", "复制路径", p).on_click({
                                let dir = dir.clone();
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(dir.to_string_lossy().into_owned()))
                                }
                            }))
                            .child(
                                action("open-dir", "folder", "打开配置目录", p)
                                    .on_click(move |_, _, cx| cx.open_with_system(&dir)),
                            ),
                    ),
                    (
                        "第三方许可 开源",
                        row().child(pref("third-party", "第三方许可", p).flex_1().child(arrow()).on_click(
                            cx.listener(|this, _, window, cx| this.open_overlay(Overlay::Notice, window, cx)),
                        )),
                    ),
                    (
                        "clash verge gpui 版本",
                        item("Verge 版本", p)
                            .child(label(concat!("GPUI v", env!("CARGO_PKG_VERSION")), 14., p.muted))
                            .child(action("copy-version", "copy", "复制版本号", p).on_click(|_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    concat!("Clash Verge GPUI v", env!("CARGO_PKG_VERSION")).into(),
                                ))
                            })),
                    ),
                    (
                        "退出程序",
                        row().child(
                            pref("quit", "退出程序", p)
                                .flex_1()
                                .child(icon("power", 22., p.danger))
                                .on_click(|_, _, cx| request_quit(cx)),
                        ),
                    ),
                ],
                &query,
                p,
            );
        let mut sections = [system, clash, basic, advanced];
        let no_results = sections.iter().all(Option::is_none);
        let mut content = column().id("settings").size_full().gap(px(12.)).overflow_y_scrollbar();
        if no_results {
            content = content.child(empty("search", "没有找到相关设置", p));
        } else if self.wide && query.is_empty() {
            content = content.child(row().w_full().items_start().gap(px(12.)).flex_shrink_0().children(
                sections.chunks_mut(2).map(|chunk| {
                    column()
                        .min_w_0()
                        .flex_1()
                        .gap(px(12.))
                        .children(chunk.iter_mut().filter_map(Option::take))
                }),
            ));
        } else {
            content = content.children(sections.into_iter().flatten());
        }
        content
    }

    pub(super) fn open_port(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let port = cx.global::<Shell>().state.mixed_port;
        self.port.update(cx, |input, cx| {
            input.set_value(if port == 0 { String::new() } else { port.to_string() }, window, cx)
        });
        self.open_overlay(Overlay::Port, window, cx);
    }

    pub(super) fn port_settings(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let port = state.mixed_port;
        let listener = state.network.lan.as_ref().map_or_else(
            || "仅监听 127.0.0.1，支持 HTTP 和 SOCKS5".to_owned(),
            |lan| format!("本机 127.0.0.1  ·  局域网 {}", lan.address.addr()),
        );
        column()
            .gap(px(15.))
            .px(px(20.))
            .pb(px(18.))
            .child(
                row()
                    .justify_between()
                    .gap(px(9.))
                    .child(label("混合代理端口", 14., p.text))
                    .child(row().w(px(158.)).child(Input::new(&self.port))),
            )
            .child(label(listener, 13., p.muted))
            .child(
                row()
                    .gap(px(8.))
                    .justify_end()
                    .when(port != 0, |line| {
                        line.child(button("copy", "copy", "复制本机地址", p).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(format!("127.0.0.1:{port}")))
                        }))
                        .child(
                            outlined("port-off", "关闭", p).on_click(cx.listener(move |this, _, _, cx| {
                                this.overlay = None;
                                submit(generation, Command::SetPort(0), cx);
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        solid("port", if port == 0 { "开启" } else { "保存" }, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.overlay = None;
                                this.apply_port(generation, cx);
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    fn apply_port(&self, generation: u64, cx: &mut App) {
        let value = self.port.read(cx).value();
        let input = value.trim();
        let port = if input.is_empty() {
            Some(DEFAULT_PORT)
        } else {
            input.parse::<u16>().ok()
        };
        if let Some(port) = port.filter(|port| *port != 0) {
            submit(generation, Command::SetPort(port), cx);
        } else {
            cx.global_mut::<Shell>().message = Some("请输入 1 到 65535 之间的端口号".to_owned());
            cx.refresh_windows();
        }
    }
}

pub(super) fn setting(glyph: &'static str, title: &'static str, subtitle: &str, p: Palette) -> Div {
    row().gap(px(11.)).child(icon(glyph, 18., p.muted)).child(
        column()
            .min_w_0()
            .flex_1()
            .gap(px(3.))
            .child(strong(title, 13., p.text))
            .child(label(subtitle.to_owned(), 12., p.muted).truncate()),
    )
}

pub(super) fn separator(p: Palette) -> Div {
    row().h(px(1.)).w_full().bg(p.border)
}

pub(super) fn toggle(id: &'static str, enabled: bool, p: Palette) -> gpui::Stateful<Div> {
    row()
        .id(id)
        .w(px(39.))
        .h(px(23.))
        .rounded_full()
        .cursor_pointer()
        .p(px(3.))
        .bg(if enabled { p.blue } else { p.border })
        .when(enabled, |line| line.justify_end())
        .child(row().size(px(17.)).rounded_full().bg(gpui::rgb(0xffffff)).shadow_sm())
}
