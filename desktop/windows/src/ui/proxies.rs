use std::sync::Arc;

use clash_verge_app::{Command, DelayReport, Mode, Snapshot, Status, can_select, group, member_name};
use clash_verge_proxy_view::{ProxyGroupView, ProxyMemberRef, ProxyViewProviderState, ProxyViewV1};
use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::input::Input;

use super::{
    Overlay, Workspace,
    chains::ChainEditor,
    style::{Palette, action, badge, button, column, empty, icon, label, outlined, panel, primary, row, strong},
};
use crate::shell::{MODES, Shell, submit};

pub(super) fn proxy_groups(view: &ProxyViewV1, mode: Mode) -> Vec<&ProxyGroupView> {
    if mode == Mode::Global {
        let mut list = Vec::new();
        if let Some(global) = view.global.as_ref() {
            list.push(global);
            if let Some(item) = global.now.as_ref().and_then(|name| group(view, name))
                && item.name != global.name
            {
                list.push(item);
            }
        }
        list
    } else {
        super::home::visible_groups(view, mode)
    }
}

fn chain_available(state: &Snapshot, group: &ProxyGroupView) -> bool {
    can_select(group)
        && (state.chains.contains_key(group.name.as_str())
            || group
                .members
                .iter()
                .filter(|m| state.chain_nodes.contains(member_name(m)))
                .take(2)
                .count()
                == 2)
}

impl Workspace {
    pub(super) fn proxy_tools(&self, state: &Snapshot, width: f32, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let target = state
            .view
            .as_deref()
            .filter(|_| width > 520. && state.mode != Mode::Direct)
            .and_then(|view| {
                let groups = proxy_groups(view, state.mode);
                let index = groups
                    .iter()
                    .position(|g| g.name == self.group.as_str() && chain_available(state, g))
                    .or_else(|| groups.iter().position(|g| chain_available(state, g)))?;
                Some((index, groups[index].name.to_string()))
            });
        row()
            .gap(px(8.))
            .child(
                outlined("providers", "代理集合", p)
                    .on_click(cx.listener(|this, _, window, cx| this.open_overlay(Overlay::Providers, window, cx))),
            )
            .child(row().children(MODES.into_iter().enumerate().map(|(i, (mode, text))| {
                let selected = mode == state.mode;
                row()
                    .id(("select-mode", i))
                    .h(px(30.))
                    .w(px(45.))
                    .justify_center()
                    .border_1()
                    .border_color(p.blue.opacity(0.5))
                    .when(i > 0, |el| el.border_l_0())
                    .when(i == 0, |el| el.rounded_l(px(4.)))
                    .when(i == 2, |el| el.rounded_r(px(4.)))
                    .when(selected, |el| el.bg(p.blue))
                    .when(!selected && state.status == Status::Running, |el| {
                        el.cursor_pointer()
                            .hover(move |e| e.bg(p.blue.opacity(0.10)))
                            .on_click(move |_, _, cx| submit(generation, Command::SetMode(mode), cx))
                    })
                    .child(label(
                        text,
                        13.,
                        if selected { gpui::rgb(0xffffff).into() } else { p.blue },
                    ))
            })))
            .when_some(target, |bar, (i, name)| {
                bar.child(action("chain-menu", "link", "链式代理", p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let state = Arc::clone(&cx.global::<Shell>().state);
                        if state.generation == generation {
                            this.focus_proxy_group(name.clone(), Some(i), window, cx);
                            this.start_chain(&state, &name);
                            cx.notify();
                        }
                    },
                )))
            })
    }

    pub(super) fn focus_proxy_group(
        &mut self,
        name: String,
        index: Option<usize>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.group = name;
        self.chain = None;
        self.show_test = false;
        self.node_scroll = gpui::UniformListScrollHandle::new();
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        if let Some(i) = index {
            self.proxy_scroll.scroll_to_item(i);
        }
    }

    pub(super) fn proxies(&self, state: &Snapshot, width: f32, p: Palette, cx: &Context<Self>) -> AnyElement {
        let Some(view) = &state.view else {
            return empty(
                "wifi",
                if state.status == Status::Starting {
                    "正在加载代理组"
                } else {
                    "请先启动内核"
                },
                p,
            )
            .into_any_element();
        };
        if state.mode == Mode::Direct {
            return empty("direct", "直连模式下，所有请求均直接连接", p).into_any_element();
        }
        let groups = proxy_groups(view, state.mode);
        if groups.is_empty() {
            return empty("wifi", "没有可用的代理组", p).into_any_element();
        }
        let list = column()
            .id("proxy-groups")
            .min_h_0()
            .h_full()
            .flex_1()
            .min_w_0()
            .pl(px(8.))
            .gap(px(8.))
            .overflow_y_scroll()
            .track_scroll(&self.proxy_scroll)
            .children(groups.iter().enumerate().map(|(i, &item)| {
                let flat = state.mode == Mode::Global && i == 0;
                let open = self.group == item.name || flat;
                let name = item.name.to_string();
                let logo = self.group_icons.images.get(&name).cloned();
                let summary = state
                    .chains
                    .get(&name)
                    .filter(|chain| item.now.as_deref() == Some(chain.name.as_str()))
                    .map_or_else(
                        || item.now.as_deref().unwrap_or("—").to_owned(),
                        |chain| chain.nodes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" → "),
                    );
                let mark = label(item.proxy_type.to_string(), 11.5, p.blue)
                    .px(px(4.))
                    .line_height(px(16.))
                    .border_1()
                    .border_color(p.blue.opacity(0.5))
                    .rounded(px(4.))
                    .flex_shrink_0();
                let header = row()
                    .id(("proxy-head", i))
                    .px(px(16.))
                    .h(px(68.))
                    .flex_shrink_0()
                    .gap(px(12.))
                    .when(!flat, |el| {
                        el.cursor_pointer()
                            .hover(move |e| e.bg(p.text.opacity(0.035)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let group = if open { String::new() } else { name.clone() };
                                this.focus_proxy_group(group, (!open).then_some(i), window, cx);
                                cx.notify();
                            }))
                    })
                    .when_some(logo, |row, logo| {
                        row.child(gpui::img(logo).size(px(32.)).flex_shrink_0())
                    })
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(5.))
                            .child(strong(item.name.to_string(), 16., p.text).truncate())
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(mark)
                                    .child(label(summary, 13., p.muted).truncate().min_w_0().flex_1()),
                            ),
                    )
                    .when(open, |el| {
                        el.child(badge(item.members.len().to_string(), p.blue, p.pale))
                    })
                    .when(!flat, |el| {
                        el.child(icon(if open { "chevron-up" } else { "chevron-down" }, 24., p.text))
                    });
                let mut section = panel(p).w_full().flex_shrink_0().child(header);
                if open {
                    section = section.child(self.expanded(state, item, width, p, cx));
                }
                section
            }))
            .pb(px(10.));
        let rail = column()
            .id("jump-groups")
            .w(px(23.))
            .flex_shrink_0()
            .max_h(gpui::relative(0.84))
            .overflow_y_scroll()
            .children(groups.iter().enumerate().map(|(i, g)| {
                let first = g
                    .name
                    .chars()
                    .find(|c| c.is_alphanumeric())
                    .or_else(|| g.name.chars().next())
                    .unwrap_or('?');
                let name = g.name.to_string();
                let scroll = self.proxy_scroll.clone();
                row()
                    .id(("jump-group", i))
                    .h(px(22.))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .justify_center()
                    .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx))
                    .hover(move |e| e.bg(p.pale))
                    .rounded(px(5.))
                    .child(label(first.to_string(), 12., p.muted))
                    .on_click(move |_, _, cx| {
                        scroll.scroll_to_item(i);
                        cx.refresh_windows();
                    })
            }));
        column()
            .size_full()
            .when(view.provider_state == ProxyViewProviderState::Unavailable, |area| {
                area.child(label("提供者暂时不可用，部分节点详情缺失。", 12., p.danger).px(px(12.)))
            })
            .child(
                row()
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .child(list)
                    .when(groups.len() > 1, |line| line.child(rail))
                    .when(groups.len() == 1, |line| line.pr(px(9.)))
                    .child(gpui_component::scroll::Scrollbar::vertical(&self.proxy_scroll)),
            )
            .into_any_element()
    }

    fn expanded(&self, state: &Snapshot, selected: &ProxyGroupView, width: f32, p: Palette, cx: &Context<Self>) -> Div {
        let view = state.view.as_ref().expect("active proxy view");
        let generation = state.generation;
        let name = selected.name.to_string();
        let focused = self.group == name || self.group.is_empty();
        let editor = self.chain_editor(&name, generation, cx);
        let chain_available = chain_available(state, selected);
        let query = if focused { self.query(cx) } else { String::new() };
        let mut indexes: Vec<_> = selected
            .members
            .iter()
            .enumerate()
            .filter(|(_, m)| editor.is_none() || state.chain_nodes.contains(member_name(m)))
            .filter(|(_, m)| query.is_empty() || member_name(m).to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
        super::picker::sort_nodes(&mut indexes, state, view, selected);
        let count = indexes.len();
        let expanded = self.show_test && focused;
        let cols = columns(width, state.layout.node_columns);
        let scroll = if focused {
            self.node_scroll.clone()
        } else {
            gpui::UniformListScrollHandle::new()
        };
        let locate = indexes
            .iter()
            .position(|&i| Some(member_name(&selected.members[i])) == selected.now.as_deref());
        let locator = scroll.clone();
        let details = state.layout.node_details;
        let actions = CardActions {
            generation,
            report: state.delay.as_ref().filter(|r| r.group == name).cloned(),
            editor,
            saved: state.chains.get(&name).map(|chain| chain.name.to_string()),
            url: self.test_url.clone(),
            running: state.delay.as_deref().is_some_and(|r| r.running),
            columns: cols,
            details,
            scroll,
        };
        let measure_target = name.clone();
        let auto = name.clone();
        column()
            .gap(px(10.))
            .px(px(12.))
            .pb(px(6.))
            .pt(px(4.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.border)
            .child(
                row()
                    .gap(px(8.))
                    .justify_between()
                    .flex_shrink_0()
                    .h(px(41.))
                    .when(focused, |el| el.child(self.search_box(p)))
                    .when(!focused, |el| el.child(column().flex_1()))
                    .child(
                        row()
                            .gap(px(5.))
                            .when(
                                selected.proxy_type == "URLTest"
                                    && selected.fixed.as_deref().is_some_and(|s| !s.is_empty()),
                                |el| {
                                    el.child(action("auto", "rotate-ccw", "恢复自动选择", p).on_click(
                                        move |_, _, cx| {
                                            submit(
                                                generation,
                                                Command::Select {
                                                    group: auto.clone(),
                                                    node: None,
                                                },
                                                cx,
                                            )
                                        },
                                    ))
                                },
                            )
                            .when(focused, |el| {
                                el.when_some(locate, |bar, i| {
                                    bar.child(action("locate-node", "locate", "定位当前节点", p).on_click(
                                        move |_, _, cx| {
                                            locator.scroll_to_item(i / cols, gpui::ScrollStrategy::Center);
                                            cx.refresh_windows();
                                        },
                                    ))
                                })
                                .child(super::picker::sort_button(state.layout.node_sort, p))
                                .child(
                                    action(
                                        "types",
                                        if details { "eye" } else { "eye-off" },
                                        if details {
                                            "隐藏节点类型"
                                        } else {
                                            "显示节点类型"
                                        },
                                        p,
                                    )
                                    .on_click(|_, _, cx| {
                                        super::navigation::set_layout(cx, |l| l.node_details = !l.node_details)
                                    }),
                                )
                            })
                            .when(chain_available && focused, |el| {
                                el.child(self.chain_button(state, &name, p, cx))
                            })
                            .child(
                                action(
                                    gpui::SharedString::from(format!("measure-{name}")),
                                    "gauge",
                                    "延迟测试",
                                    p,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.group.clone_from(&measure_target);
                                    this.show_test = !expanded;
                                    this.chain = None;
                                    cx.notify();
                                })),
                            )
                            .child(
                                action(
                                    gpui::SharedString::from(format!("refresh-{name}")),
                                    "refresh-cw",
                                    "刷新",
                                    p,
                                )
                                .on_click(move |_, _, cx| submit(generation, Command::Refresh, cx)),
                            ),
                    ),
            )
            .when(expanded, |area| area.child(self.delay_bar(state, &name, count, p, cx)))
            .children(self.chain_panel(state, selected, p, cx))
            .child(grid(Arc::clone(view), name, indexes, actions, p))
    }

    fn delay_bar(&self, state: &Snapshot, name: &str, count: usize, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let bar = row().gap(px(10.)).flex_shrink_0();
        if let Some(report) = state.delay.as_deref().filter(|report| report.running) {
            return bar
                .child(strong(report.group.clone(), 12., p.text).min_w_0().flex_1().truncate())
                .child(label(
                    format!("已测 {} / {}", report.results.len(), report.total),
                    12.,
                    p.muted,
                ))
                .child(
                    button("cancel-test", "x", "取消", p)
                        .on_click(move |_, _, cx| submit(generation, Command::CancelDelay, cx)),
                );
        }
        let url = self.test_url.clone();
        let group = name.to_owned();
        let filter = self.query(cx);
        bar.child(row().min_w_0().flex_1().child(Input::new(&url).cleanable(true)))
            .child(label(format!("当前 {count} 项"), 12., p.muted))
            .child(primary("start-test", "play", "开始").on_click(move |_, _, cx| {
                submit(
                    generation,
                    Command::MeasureDelay {
                        group: group.clone(),
                        filter: filter.clone(),
                        url: url.read(cx).value().to_string(),
                    },
                    cx,
                );
            }))
    }
}

struct CardActions {
    generation: u64,
    report: Option<Arc<DelayReport>>,
    editor: Option<ChainEditor>,
    saved: Option<String>,
    details: bool,
    columns: usize,
    url: gpui::Entity<gpui_component::input::InputState>,
    running: bool,
    scroll: gpui::UniformListScrollHandle,
}

fn columns(width: f32, requested: u8) -> usize {
    match requested {
        1..=5 => usize::from(requested),
        _ if width > 1920. => 5,
        _ if width > 1450. => 4,
        _ if width > 1024. => 3,
        _ if width >= 600. => 2,
        _ => 1,
    }
}

fn grid(view: Arc<ProxyViewV1>, name: String, indexes: Vec<usize>, actions: CardActions, p: Palette) -> AnyElement {
    let cols = actions.columns;
    let row_height = if cols == 1 { 48. } else { 64. };
    let count = indexes.len().div_ceil(cols);
    let panel = column().h(px((count as f32 * row_height).clamp(row_height, 384.)));
    if indexes.is_empty() {
        return panel
            .child(label("没有匹配的节点", 14., p.muted).text_center())
            .into_any_element();
    }
    let scroll = actions.scroll.clone();
    panel
        .child(
            uniform_list(
                gpui::SharedString::from(format!("nodes-{name}")),
                count,
                move |range, _, _| {
                    let Some(section) = group(&view, &name) else {
                        return Vec::new();
                    };
                    range
                        .map(|row_index| {
                            let first = row_index * cols;
                            row()
                                .w_full()
                                .gap(px(8.))
                                .h(px(row_height))
                                .pb(px(8.))
                                .children((first..first + cols).map(|slot| {
                                    column()
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .when_some(indexes.get(slot), |cell, &index| {
                                            cell.child(card(&view, section, index, &actions, p))
                                        })
                                }))
                        })
                        .collect()
                },
            )
            .track_scroll(&scroll)
            .flex_1()
            .min_h_0()
            .w_full(),
        )
        .into_any_element()
}

fn node_tag(text: &str, p: Palette) -> Div {
    label(text.to_owned(), 10., p.muted)
        .line_height(px(13.))
        .px(px(3.))
        .border_1()
        .rounded(px(4.))
        .border_color(p.muted.opacity(0.4))
        .flex_shrink_0()
}

fn node_content(view: &ProxyViewV1, member: &ProxyMemberRef, actions: &CardActions, p: Palette) -> Div {
    let name = member_name(member);
    let (kind, now, caps) = match member {
        ProxyMemberRef::Node { record_id, .. } => view.records.get(record_id).map_or(("未知", None, None), |node| {
            (node.proxy_type.as_str(), None, Some(&node.capabilities))
        }),
        ProxyMemberRef::Group { name } => group(view, name).map_or(("代理组", None, None), |child| {
            (
                child.proxy_type.as_str(),
                child.now.as_deref(),
                Some(&child.capabilities),
            )
        }),
        ProxyMemberRef::Unresolved { .. } => ("详情不可用", None, None),
    };
    let kind = match kind {
        "Reject" if actions.saved.as_deref() == Some(name) => "代理链不可用",
        _ if actions.saved.as_deref() == Some(name) => "代理链",
        other => other,
    };
    let single = actions.columns == 1;
    let text = if let Some(current) = now.filter(|_| single && actions.details) {
        format!("{name} - {current}")
    } else {
        name.to_owned()
    };
    let mut content = if single {
        row().gap(px(8.))
    } else {
        column().justify_center().gap(px(4.))
    };
    content = content
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .child(label(text, 14., p.text).truncate().min_w_0());
    if !actions.details {
        return content;
    }
    let mut tags = row()
        .min_w_0()
        .overflow_hidden()
        .gap(px(4.))
        .when_some(now.filter(|_| !single), |line, s| {
            line.child(label(s.to_owned(), 12., p.muted).truncate().min_w_0())
        })
        .child(node_tag(kind, p));
    if let Some(caps) = caps {
        for (enabled, key) in [
            (caps.udp, "UDP"),
            (caps.xudp, "XUDP"),
            (caps.tfo, "TFO"),
            (caps.mptcp, "MPTCP"),
            (caps.smux, "SMUX"),
        ] {
            if enabled {
                tags = tags.child(node_tag(key, p));
            }
        }
    }
    content.child(tags)
}

fn node_control(
    view: &ProxyViewV1,
    section: &ProxyGroupView,
    index: usize,
    selected: bool,
    actions: &CardActions,
    p: Palette,
) -> Div {
    let member = &section.members[index];
    let name = member_name(member);
    let mut control = row().relative().flex_shrink_0().justify_end();
    if let Some(editor) = &actions.editor {
        return control.when_some(editor.order(name), |line, n| {
            line.child(badge(format!("第 {n} 跳"), p.blue, p.surface))
        });
    }
    let report = actions.report.as_deref();
    let delay = super::picker::member_delay(report, view, member);
    let preset = matches!(name, "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE")
        || matches!(member, ProxyMemberRef::Unresolved { .. });
    if preset {
        return control;
    }
    let selected_icon = if section.fixed.as_deref() == Some(name) {
        "pin"
    } else {
        "circle-check"
    };
    if report.is_some_and(|r| r.running && r.target.as_deref() == Some(name)) {
        return control.child(icon("timer", 18., p.blue));
    }
    if selected && delay.is_none() {
        control = control.child(
            row()
                .absolute()
                .right(px(4.))
                .when(!actions.running, |v| v.group_hover("node-card", |v| v.opacity(0.)))
                .child(icon(selected_icon, 17., p.blue)),
        );
    }
    let (title, color) = match delay {
        None => ("测试".to_owned(), p.blue),
        Some(0) => ("超时".to_owned(), p.danger),
        Some(ms) => (
            ms.to_string(),
            if ms < 200 {
                p.green
            } else if ms < 500 {
                p.secondary
            } else {
                p.danger
            },
        ),
    };
    let url = actions.url.clone();
    let name = name.to_owned();
    let group = section.name.to_string();
    let generation = actions.generation;
    control.child(
        label(title, 13., color)
            .id(("node-test", index))
            .px(px(6.))
            .py(px(3.))
            .rounded(px(4.))
            .when(delay.is_none(), |v| {
                v.opacity(0.)
                    .when(!actions.running, |v| v.group_hover("node-card", |v| v.opacity(1.)))
            })
            .when(!actions.running, |v| {
                v.cursor_pointer()
                    .hover(move |v| v.bg(p.blue.opacity(0.13)))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        submit(
                            generation,
                            Command::MeasureNode {
                                group: group.clone(),
                                node: name.clone(),
                                url: url.read(cx).value().to_string(),
                            },
                            cx,
                        );
                    })
            }),
    )
}

fn card(view: &ProxyViewV1, section: &ProxyGroupView, index: usize, actions: &CardActions, p: Palette) -> AnyElement {
    let member = &section.members[index];
    let name = member_name(member);
    let owner = actions.editor.as_ref().map(ChainEditor::owner);
    let resolved = !matches!(member, ProxyMemberRef::Unresolved { .. });
    let selected = resolved
        && actions
            .editor
            .as_ref()
            .map_or_else(|| section.now.as_deref() == Some(name), |e| e.order(name).is_some());
    let generation = actions.generation;
    let title = name.to_owned();
    let hint = title.clone();
    let group_name = section.name.to_string();
    let base = if p.dark { gpui::rgb(0x24252f).into() } else { p.surface };
    row()
        .id(("proxy", index))
        .group("node-card")
        .w_full()
        .min_w_0()
        .h_full()
        .gap(px(5.))
        .pl(px(if selected { 9. } else { 12. }))
        .pr(px(8.))
        .rounded(px(6.))
        .overflow_hidden()
        .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(hint.clone()).build(w, cx))
        .bg(base)
        .when(selected, |v| {
            v.border_l(px(3.))
                .border_color(p.blue)
                .bg(p.blue.opacity(if p.dark { 0.35 } else { 0.15 }))
        })
        .when(!resolved, |v| v.opacity(0.55))
        .when(resolved && can_select(section), |v| {
            v.cursor_pointer()
                .hover(move |v| v.bg(p.blue.opacity(if selected { 0.2 } else { 0.08 })))
                .on_click(move |_, _, cx| {
                    if let Some(owner) = &owner {
                        let _ = owner.update(cx, |this, cx| this.toggle_hop(&title, cx));
                        return;
                    }
                    submit(
                        generation,
                        Command::Select {
                            group: group_name.clone(),
                            node: Some(title.clone()),
                        },
                        cx,
                    )
                })
        })
        .child(node_content(view, member, actions, p))
        .child(node_control(view, section, index, selected, actions, p))
        .into_any_element()
}
