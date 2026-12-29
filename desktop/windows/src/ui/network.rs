use clash_verge_app::{
    Command, DEFAULT_PORT, DnsMode, DnsSettings, ProxyMode, ServiceAction, ServiceStatus, Snapshot, Status, TunRouting,
    TunStack,
};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};

use super::{
    Page, Workspace,
    settings::{separator, setting, toggle},
    style::{Palette, badge, button, column, dot, icon, label, panel, primary, row, strong},
};
use crate::shell::{Shell, approve_network, dns_mode, submit};

pub(super) struct RoutingEditor {
    pub(super) original: TunRouting,
    mtu: Entity<InputState>,
    strict: bool,
    excluded: Entity<InputState>,
}

pub(super) struct DnsEditor {
    pub(super) active: usize,
    pub(super) original: DnsSettings,
    mode: DnsMode,
    input: Entity<InputState>,
}

pub(super) fn approval(p: Palette, cx: &App) -> Option<Div> {
    let request = cx.global::<Shell>().network_prompt.as_ref()?;
    Some(
        column()
            .flex_shrink_0()
            .p(px(13.))
            .gap(px(8.))
            .rounded(px(11.))
            .bg(p.pale)
            .child(
                row()
                    .gap(px(8.))
                    .child(icon("shield-check", 17., p.blue))
                    .child(strong(request.title, 14., p.text).flex_1())
                    .child(button("cancel-network", "x", "取消", p).on_click(|_, _, cx| {
                        cx.global_mut::<Shell>().network_prompt = None;
                        cx.refresh_windows();
                    }))
                    .child(primary("confirm-network", "check", "确认").on_click(|_, _, cx| approve_network(cx))),
            )
            .child(label(request.detail.clone(), 12., p.text)),
    )
}

fn segmented<const N: usize>(
    options: [(&'static str, bool, Command); N],
    generation: u64,
    enabled: bool,
    p: Palette,
) -> Div {
    row()
        .p(px(3.))
        .h(px(35.))
        .rounded(px(9.))
        .bg(p.subtle)
        .flex_shrink_0()
        .when(!enabled, |bar| bar.opacity(0.55))
        .children(options.map(|(title, selected, command)| {
            row()
                .id(title)
                .px(px(12.))
                .h_full()
                .justify_center()
                .rounded(px(7.))
                .when(selected, |item| item.bg(p.surface).shadow_sm())
                .when(enabled && !selected, |item| {
                    item.cursor_pointer()
                        .hover(move |item| item.bg(p.border))
                        .on_click(move |_, _, cx| submit(generation, command.clone(), cx))
                })
                .child(strong(title, 12., if selected { p.blue } else { p.muted }))
        }))
}

fn card(p: Palette) -> Div {
    panel(p).flex_shrink_0().p(px(17.)).gap(px(13.))
}

#[derive(Clone, Copy)]
pub(super) enum Section {
    Proxy = 1,
    Lan,
    Tun,
    Service,
}

impl Workspace {
    pub(super) fn open_network(&mut self, section: Section, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.navigate(Page::Network, window, cx);
        self.network_scroll.scroll_to_top_of_item(section as usize);
    }

    pub(super) fn lan_switch(
        &self,
        state: &Snapshot,
        busy: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let generation = state.generation;
        let network = &state.network;
        let active = network.lan.is_some();
        let single = if let [lan] = network.interfaces.as_slice() {
            Some(lan.clone())
        } else {
            None
        };
        let enabled = !busy
            && state.status == Status::Running
            && network.service != ServiceStatus::Isolated
            && (active || !network.interfaces.is_empty());
        toggle("toggle-lan", active, p)
            .when(!enabled, |item| item.opacity(0.45).cursor_default())
            .when(enabled, |item| {
                item.on_click(cx.listener(move |this, _, window, cx| {
                    if active {
                        this.choosing_lan = false;
                        submit(generation, Command::SetLan(None), cx);
                    } else if let Some(lan) = &single {
                        this.choosing_lan = false;
                        submit(generation, Command::SetLan(Some(lan.clone())), cx);
                    } else {
                        if this.page != Page::Network {
                            this.open_network(Section::Lan, window, cx);
                        }
                        this.choosing_lan = !this.choosing_lan;
                    }
                    cx.notify();
                }))
            })
    }

    pub(super) fn network(&self, state: &Snapshot, width: f32, p: Palette, cx: &Context<Self>) -> impl IntoElement {
        let generation = state.generation;
        let network = &state.network;
        let busy = cx.global::<Shell>().pending != 0;
        let isolated = network.service == ServiceStatus::Isolated;
        let resume = network.resume;
        let status = if isolated {
            "隔离模式 · 系统代理、TUN 和服务操作已禁用"
        } else if let Some(reason) = network.conflict.as_deref() {
            reason
        } else if network.tun || network.proxy != ProxyMode::Off {
            "正在管理系统网络"
        } else {
            "未接管系统网络"
        };
        column()
            .id("network-settings")
            .track_scroll(&self.network_scroll)
            .size_full()
            .gap(px(13.))
            .overflow_y_scroll()
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(9.))
                    .child(dot(if isolated || network.conflict.is_some() {
                        p.muted
                    } else {
                        p.green
                    }))
                    .child(label(status.to_owned(), 12., p.muted).min_w_0().flex_1())
                    .child(
                        button("inspect-network", "refresh-cw", "刷新", p).on_click(move |_, _, cx| {
                            submit(generation, Command::InspectNetwork, cx);
                        }),
                    ),
            )
            .child(self.system_proxy(state, width, busy, p, cx))
            .child(self.lan(state, busy, p, cx))
            .child(
                tun(state, width, busy, p)
                    .child(separator(p))
                    .child(self.routing(state, p, cx))
                    .child(separator(p))
                    .child(self.dns(state, p, cx)),
            )
            .child(service(state, busy, p))
            .child(
                card(p).child(
                    setting("rotate-cw", "启动时恢复", "恢复上次退出时的系统代理和 TUN", p).child(
                        toggle("resume-network", resume, p)
                            .when(isolated || busy, |item| item.opacity(0.45).cursor_default())
                            .when(!isolated && !busy, |item| {
                                item.on_click(move |_, _, cx| {
                                    submit(generation, Command::ResumeNetwork(!resume), cx);
                                })
                            }),
                    ),
                ),
            )
    }

    fn lan(&self, state: &Snapshot, busy: bool, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let network = &state.network;
        let active = network.lan.is_some();
        let interfaces = &network.interfaces;
        let isolated = network.service == ServiceStatus::Isolated;
        let running = state.status == Status::Running;
        let enabled = !busy && running && !isolated && (active || !interfaces.is_empty());
        let choosing = self.choosing_lan && interfaces.len() > 1 && enabled;
        let port = if state.mixed_port == 0 {
            DEFAULT_PORT
        } else {
            state.mixed_port
        };
        let caption = if isolated {
            "隔离模式下不可开启局域网连接".to_owned()
        } else if state.status == Status::Starting {
            "正在启动内核…".to_owned()
        } else if !running {
            "请先启动内核".to_owned()
        } else if let Some(lan) = &network.lan {
            format!("{}  ·  仅允许 {}  ·  本次运行有效", lan.name, lan.address.trunc())
        } else if let Some(reason) = &network.lan_error {
            reason.clone()
        } else {
            match interfaces.as_slice() {
                [] => "未检测到可用的内网 IPv4 地址".into(),
                [lan] => format!("开启后使用 {}  ·  {}", lan.endpoint(port), lan.name),
                _ => "开启时选择网卡，仅共享给同网段设备".into(),
            }
        };
        let mut heading = setting("network", "允许局域网连接", &caption, p);
        if choosing || (active && interfaces.len() > 1 && enabled) {
            heading = heading.child(
                button(
                    "pick-lan",
                    if choosing { "x" } else { "arrow-left-right" },
                    if choosing { "取消" } else { "切换网卡" },
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choosing_lan = !choosing;
                    cx.notify();
                })),
            );
        }
        let switch = self.lan_switch(state, busy, p, cx);
        let mut section = card(p).child(heading.child(switch));
        if choosing {
            section = section
                .child(separator(p))
                .children(interfaces.iter().enumerate().map(|(index, lan)| {
                    let selected = network.lan.as_ref() == Some(lan);
                    let endpoint = lan.endpoint(port).to_string();
                    let lan = lan.clone();
                    row()
                        .gap(px(10.))
                        .child(label(lan.name.clone(), 12., p.text).min_w_0().flex_1().truncate())
                        .child(strong(endpoint, 12., p.text))
                        .child(
                            button(
                                ("choose-lan", index),
                                if selected { "check" } else { "arrow-right" },
                                if selected { "当前" } else { "选择" },
                                p,
                            )
                            .when(selected, |item| item.opacity(0.6).cursor_default())
                            .when(!selected, |item| {
                                item.on_click(cx.listener(move |this, _, _, cx| {
                                    this.choosing_lan = false;
                                    submit(generation, Command::SetLan(Some(lan.clone())), cx);
                                }))
                            }),
                        )
                }));
        } else if let Some(lan) = &network.lan {
            let endpoint = lan.endpoint(port).to_string();
            section = section.child(
                row()
                    .gap(px(10.))
                    .bg(p.subtle)
                    .rounded(px(9.))
                    .px(px(11.))
                    .py(px(9.))
                    .child(
                        column()
                            .gap(px(2.))
                            .min_w_0()
                            .flex_1()
                            .child(strong(endpoint.clone(), 14., p.text))
                            .child(label("HTTP / SOCKS5  ·  TCP", 11., p.muted)),
                    )
                    .child(button("copy-lan", "copy", "复制地址", p).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(endpoint.clone()));
                    })),
            );
        }
        section
    }

    fn system_proxy(&self, state: &Snapshot, width: f32, busy: bool, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let active = state.network.proxy;
        let possible = state.network.can_take_over() && state.status == Status::Running;
        let enabled = !busy && (possible || active != ProxyMode::Off);
        let saved = self.bypass.read(cx).value().trim() == state.network.bypass;
        let caption = match (active, state.mixed_port) {
            (_, 0) => format!("开启后使用 127.0.0.1:{DEFAULT_PORT}"),
            (ProxyMode::Pac, port) => format!("本地脚本  ·  127.0.0.1:{port}"),
            (_, port) => format!("混合端口  ·  127.0.0.1:{port}"),
        };
        let choices = segmented(
            [
                ("关闭", ProxyMode::Off),
                ("手动", ProxyMode::Manual),
                ("PAC", ProxyMode::Pac),
            ]
            .map(|(title, mode)| (title, mode == active, Command::SetSystemProxy(mode))),
            generation,
            enabled,
            p,
        );
        card(p)
            .child(setting("globe", "系统代理", &caption, p).child(choices))
            .child(separator(p))
            .child(
                row()
                    .gap(px(10.))
                    .child(strong("附加绕过地址", 12., p.text))
                    .child(label(
                        if width < 500. {
                            "分号分隔"
                        } else {
                            "本机和局域网默认直连，多个地址用分号分隔"
                        },
                        11.,
                        p.muted,
                    )),
            )
            .child(
                row()
                    .gap(px(8.))
                    .child(row().min_w_0().flex_1().child(Input::new(&self.bypass)))
                    .child(
                        button("apply-bypass", "check", if saved { "已保存" } else { "保存" }, p)
                            .when(saved || busy, |item| item.cursor_default().opacity(0.7))
                            .when(!saved && !busy, |item| {
                                item.on_click(cx.listener(move |this, _, _, cx| {
                                    let input = this.bypass.read(cx).value().to_string();
                                    submit(generation, Command::SetBypass(input), cx);
                                }))
                            }),
                    )
                    .child(
                        button("network-port", "ethernet-port", "端口", p)
                            .on_click(cx.listener(|this, _, window, cx| this.open_port(window, cx))),
                    ),
            )
    }

    fn routing(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let original = state.network.routing.clone();
        let generation = state.generation;
        let caption = format!(
            "MTU {}  ·  {}  ·  排除 {} 个网段",
            original.mtu,
            if original.strict {
                "严格路由"
            } else {
                "自动路由"
            },
            original.excluded.len()
        );
        let heading = setting("settings-2", "路由与 MTU", &caption, p).child(
            button(
                "edit-routing",
                "settings-2",
                if self.routing_editor.is_some() {
                    "收起"
                } else {
                    "编辑"
                },
                p,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.routing_editor.take().is_none() {
                    this.routing_editor = Some(RoutingEditor {
                        mtu: cx.new(|cx| InputState::new(window, cx).default_value(original.mtu.to_string())),
                        strict: original.strict,
                        excluded: cx.new(|cx| {
                            InputState::new(window, cx)
                                .placeholder("192.168.0.0/16; fd00::/8")
                                .default_value(original.addresses())
                        }),
                        original: original.clone(),
                    });
                }
                cx.notify();
            })),
        );
        let section = column().gap(px(10.)).child(heading);
        let Some(editor) = &self.routing_editor else {
            return section;
        };
        section
            .child(
                row()
                    .gap(px(10.))
                    .child(strong("MTU", 12., p.text))
                    .child(row().w(px(85.)).child(Input::new(&editor.mtu)))
                    .child(label("1280 – 9000", 11., p.muted))
                    .child(row().flex_1())
                    .child(strong("严格路由", 12., p.text))
                    .child(
                        toggle("route-strict", editor.strict, p).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(editor) = &mut this.routing_editor {
                                editor.strict = !editor.strict;
                            }
                            cx.notify();
                        })),
                    ),
            )
            .when(editor.strict, |section| {
                section.child(label(
                    "严格路由会添加临时防火墙规则，限制其他网卡的 DNS 请求。",
                    12.,
                    p.muted,
                ))
            })
            .child(strong("排除网段", 12., p.text))
            .child(Input::new(&editor.excluded))
            .child(label(
                "这些网段不经过 TUN。填写 IPv4 或 IPv6 CIDR，用分号分隔。",
                12.,
                p.muted,
            ))
            .child(
                row()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("reset-routing", "rotate-cw", "默认", p).on_click(cx.listener(
                        |this, _, window, cx| {
                            if let Some(editor) = &mut this.routing_editor {
                                let defaults = TunRouting::default();
                                editor.strict = defaults.strict;
                                editor
                                    .mtu
                                    .update(cx, |field, cx| field.set_value(defaults.mtu.to_string(), window, cx));
                                editor
                                    .excluded
                                    .update(cx, |field, cx| field.set_value(defaults.addresses(), window, cx));
                            }
                            cx.notify();
                        },
                    )))
                    .child(
                        primary("save-routing", "check", "保存").on_click(cx.listener(move |this, _, _, cx| {
                            let Some(editor) = &this.routing_editor else { return };
                            let result = TunRouting::parse(
                                &editor.mtu.read(cx).value(),
                                editor.strict,
                                &editor.excluded.read(cx).value(),
                            );
                            match result {
                                Ok(settings) if settings != editor.original => {
                                    submit(generation, Command::SetTunRouting(settings), cx)
                                }
                                Ok(_) => this.routing_editor = None,
                                Err(error) => cx.global_mut::<Shell>().message = Some(error.to_string()),
                            }
                            cx.notify();
                        })),
                    ),
            )
    }

    fn dns(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let dns = &state.network.dns;
        let mode = dns_mode(dns.mode);
        let active = state.active;
        let generation = state.generation;
        let name = state.profiles.get(active).map_or("", String::as_str);
        let caption = format!("{name}  ·  {mode}  ·  {}", dns.addresses());
        let original = dns.clone();
        let mut section = column().gap(px(10.)).child(
            setting("server-cog", "当前配置的 DNS", &caption, p).child(
                button(
                    "edit-dns",
                    "settings-2",
                    if self.dns_editor.is_some() { "收起" } else { "编辑" },
                    p,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.dns_editor.take().is_none() {
                        let input = cx.new(|cx| InputState::new(window, cx).default_value(original.addresses()));
                        this.dns_editor = Some(DnsEditor {
                            active,
                            original: original.clone(),
                            mode: original.mode,
                            input,
                        });
                    }
                    cx.notify();
                })),
            ),
        );
        if let Some(editor) = &self.dns_editor {
            section = section
                .child(
                    row()
                        .gap(px(8.))
                        .children([("Fake IP", DnsMode::FakeIp), ("Redir Host", DnsMode::RedirHost)].map(
                            |(label, choice)| {
                                let selected = editor.mode == choice;
                                row()
                                    .id(label)
                                    .h(px(31.))
                                    .px(px(11.))
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .bg(if selected { p.pale } else { p.subtle })
                                    .child(strong(label, 12., if selected { p.blue } else { p.muted }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(draft) = &mut this.dns_editor {
                                            draft.mode = choice;
                                        }
                                        cx.notify();
                                    }))
                            },
                        ))
                        .child(row().flex_1())
                        .child(button("reset-dns", "rotate-cw", "默认", p).on_click(cx.listener(
                            |this, _, window, cx| {
                                if let Some(draft) = &mut this.dns_editor {
                                    let saved = DnsSettings::default();
                                    draft.mode = saved.mode;
                                    draft
                                        .input
                                        .update(cx, |input, cx| input.set_value(saved.addresses(), window, cx));
                                }
                                cx.notify();
                            },
                        ))),
                )
                .child(label(
                    "仅在开启 TUN 时生效。输入 1 至 4 个 IP 地址，用分号分隔。",
                    12.,
                    p.muted,
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .child(row().min_w_0().flex_1().child(Input::new(&editor.input)))
                        .child(
                            primary("save-dns", "check", "保存").on_click(cx.listener(move |this, _, _, cx| {
                                let Some(draft) = &this.dns_editor else { return };
                                match DnsSettings::parse(draft.mode, &draft.input.read(cx).value()) {
                                    Ok(dns) if dns != draft.original => submit(generation, Command::SetTunDns(dns), cx),
                                    Ok(_) => this.dns_editor = None,
                                    Err(error) => cx.global_mut::<Shell>().message = Some(error.to_string()),
                                }
                                cx.notify();
                            })),
                        ),
                );
        }
        section
    }
}

fn tun(state: &Snapshot, width: f32, busy: bool, p: Palette) -> Div {
    let generation = state.generation;
    let network = &state.network;
    let enabled = network.tun;
    let allowed = !busy && (enabled || (state.status == Status::Running && network.can_tun()));
    let caption = if enabled {
        "VergeGPUI  ·  自动路由与 DNS 劫持"
    } else if network.service == ServiceStatus::Isolated {
        "隔离模式下可保存协议栈和 DNS"
    } else if !network.service_mode && !network.elevated {
        "请启用服务模式或以管理员身份运行"
    } else {
        "自动配置路由并接管 DNS 请求"
    };
    let stacks = segmented(
        [
            ("Mixed", TunStack::Mixed),
            ("System", TunStack::System),
            ("gVisor", TunStack::Gvisor),
        ]
        .map(|(title, stack)| (title, stack == network.stack, Command::SetTunStack(stack))),
        generation,
        !busy,
        p,
    );
    card(p)
        .child(
            setting("route", "虚拟网卡 · TUN", caption, p).child(
                toggle("toggle-tun", enabled, p)
                    .when(!allowed, |item| item.opacity(0.45).cursor_default())
                    .when(allowed, |item| {
                        item.on_click(move |_, _, cx| submit(generation, Command::SetTun(!enabled), cx))
                    }),
            ),
        )
        .child(separator(p))
        .child(
            row()
                .gap(px(10.))
                .justify_between()
                .child(strong(if width < 490. { "协议栈" } else { "TUN 协议栈" }, 12., p.text))
                .child(stacks),
        )
}

fn service(state: &Snapshot, busy: bool, p: Palette) -> Div {
    let generation = state.generation;
    let network = &state.network;
    let active = network.service_mode;
    let status = network.service;
    let running = status == ServiceStatus::Running;
    let allowed = !busy && (active || running);
    let (text, description) = match status {
        ServiceStatus::Isolated => ("已隔离", "此会话不连接 Windows 服务"),
        ServiceStatus::Missing => ("未安装", "安装后，普通用户可启用 TUN"),
        ServiceStatus::Stopped => ("已停止", "启动独立服务后可开启服务模式"),
        ServiceStatus::Running if active => ("运行中", "内核由 Clash Verge GPUI Service 托管"),
        ServiceStatus::Running => ("已就绪", "开启后由独立服务运行内核"),
        ServiceStatus::Pending => ("处理中", "正在切换 Windows 服务状态"),
        ServiceStatus::Incompatible => ("不可用", "同名服务不属于当前用户或安装路径不匹配"),
        ServiceStatus::Unavailable => ("不可用", "无法读取独立服务状态"),
    };
    let action = |id, glyph, title, command| {
        button(id, glyph, title, p)
            .when(busy, |item| item.opacity(0.45).cursor_default())
            .when(!busy, |item| {
                item.on_click(move |_, _, cx| submit(generation, Command::ManageService(command), cx))
            })
    };
    card(p)
        .child(
            setting("server", "服务模式", description, p)
                .child(badge(text, if running { p.green } else { p.muted }, p.subtle))
                .child(
                    toggle("service-mode", active, p)
                        .when(!allowed, |item| item.opacity(0.45).cursor_default())
                        .when(allowed, |item| {
                            item.on_click(move |_, _, cx| submit(generation, Command::SetServiceMode(!active), cx))
                        }),
                ),
        )
        .when(status == ServiceStatus::Missing, |card| {
            card.child(row().justify_end().child(action(
                "service-install",
                "shield-plus",
                "安装并启动",
                ServiceAction::Install,
            )))
        })
        .when(
            !active && matches!(status, ServiceStatus::Running | ServiceStatus::Stopped),
            |card| {
                card.child(
                    row()
                        .justify_end()
                        .gap(px(8.))
                        .child(if running {
                            action("service-stop", "square", "停止服务", ServiceAction::Stop)
                        } else {
                            action("service-start", "play", "启动服务", ServiceAction::Start)
                        })
                        .child(action("service-repair", "wrench", "修复", ServiceAction::Repair))
                        .child(action("service-uninstall", "unplug", "卸载", ServiceAction::Uninstall)),
                )
            },
        )
}
