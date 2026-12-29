use super::{
    Overlay, Page, Workspace,
    home::date,
    style::{Palette, action, badge, bytes, column, empty, label, outlined, row, solid},
};
use crate::shell::{Shell, submit};
use clash_verge_app::{Activity, Command, Snapshot};
use gpui::{
    ClipboardItem, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::{
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use std::sync::Arc;

const LEVELS: [&str; 5] = ["全部", "调试", "信息", "警告", "错误"];

fn log_level(level: &str) -> usize {
    match level {
        "debug" => 1,
        "info" => 2,
        "warning" | "warn" => 3,
        "error" | "fatal" | "err" => 4,
        _ => 0,
    }
}

fn policy_color(policy: &str, p: Palette) -> gpui::Hsla {
    match policy {
        "REJECT" | "REJECT-DROP" => p.danger,
        "DIRECT" => p.text,
        _ => {
            let index = policy.encode_utf16().map(usize::from).sum::<usize>() % 5;
            [p.blue, p.secondary, rgb(0x0288d1).into(), rgb(0xed6c02).into(), p.green][index]
        }
    }
}

pub(super) fn toolbar() -> Div {
    row().gap(px(9.)).px(px(10.)).py(px(8.)).w_full().flex_shrink_0()
}

pub(super) fn filter_menu(
    key: &'static str,
    choices: &'static [&'static str],
    current: usize,
    select: fn(&mut Workspace, usize),
    cx: &Context<Workspace>,
) -> impl IntoElement + use<> {
    let owner = cx.weak_entity();
    Button::new(key)
        .outline()
        .label(choices[current])
        .child(gpui_component::IconName::ChevronDown)
        .dropdown_menu(move |mut menu, _, _| {
            for (i, &choice) in choices.iter().enumerate() {
                let owner = owner.clone();
                menu = menu.item(
                    PopupMenuItem::new(choice)
                        .checked(i == current)
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                select(this, i);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
}

impl Workspace {
    pub(super) fn list_tools(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let paused = self.pause_logs;
        let table = state.layout.table;
        match self.page {
            Page::Logs => row()
                .gap(px(12.))
                .child(
                    action(
                        "pause-logs",
                        if paused { "play-circle" } else { "pause-circle" },
                        if paused { "继续" } else { "暂停" },
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pause_logs = !paused;
                        cx.global::<Shell>().client.set_activity(if paused {
                            Activity::Logs
                        } else {
                            Activity::Sidebar
                        });
                        cx.notify();
                    })),
                )
                .child(
                    action(
                        "log-order",
                        "arrow-down-up",
                        if self.oldest_logs {
                            "按时间降序"
                        } else {
                            "按时间升序"
                        },
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.oldest_logs = !this.oldest_logs;
                        cx.notify();
                    })),
                )
                .child(
                    solid("clear-logs", "清空", p).on_click(move |_, _, cx| submit(generation, Command::ClearLogs, cx)),
                ),
            Page::Rules => row().child(
                outlined("rule-sets", "规则集合", p)
                    .on_click(cx.listener(|this, _, window, cx| this.open_overlay(Overlay::RuleSets, window, cx))),
            ),
            Page::Connections => row()
                .gap(px(14.))
                .when(self.wide, |line| {
                    line.child(label(format!("已下载  {}", bytes(state.download)), 14., p.text))
                        .child(label(format!("已上传  {}", bytes(state.upload)), 14., p.text))
                })
                .child(
                    action(
                        "conn-layout",
                        if table { "rows" } else { "table" },
                        if table { "列表视图" } else { "表格视图" },
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.connection_order = 0;
                        this.ascending = false;
                        super::navigation::set_layout(cx, |layout| layout.table = !layout.table);
                    })),
                )
                .child(
                    solid("close-all", "关闭全部", p)
                        .when(state.connections.is_empty(), |b| b.opacity(0.5).cursor_default())
                        .when(!state.connections.is_empty(), |b| {
                            b.on_click(move |_, _, cx| submit(generation, Command::CloseConnection(None), cx))
                        }),
                ),
            _ => row(),
        }
    }

    pub(super) fn rules(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let rules = Arc::clone(&state.rules);
        let query = self.query(cx);
        let indexes = rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| matches_query(&query, &[&rule.kind, &rule.payload, &rule.proxy]))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let count = indexes.len();
        column()
            .size_full()
            .child(toolbar().child(self.search_box(p).max_w_full()))
            .when(count == 0, |body| body.child(empty("route", "没有匹配的规则", p)))
            .when(count > 0, |body| {
                body.child(
                    uniform_list("rules", count, move |range, _, _| {
                        range
                            .map(|index| {
                                let position = indexes[index];
                                let rule = &rules[position];
                                let payload = if rule.payload.is_empty() {
                                    "-".to_owned()
                                } else {
                                    rule.payload.clone()
                                };
                                let rule_text = format!("{},{},{}", rule.kind, rule.payload, rule.proxy);
                                row()
                                    .id(("rule", position))
                                    .w_full()
                                    .h(px(58.))
                                    .px(px(16.))
                                    .gap(px(18.))
                                    .pt(px(4.))
                                    .items_start()
                                    .border_b_1()
                                    .border_color(p.divider)
                                    .hover(move |r| r.bg(p.subtle))
                                    .child(
                                        label((position + 1).to_string(), 14., p.muted)
                                            .min_w(px(30.))
                                            .text_center()
                                            .line_height(px(28.)),
                                    )
                                    .child(
                                        column()
                                            .flex_1()
                                            .min_w_0()
                                            .child(label(payload, 16., p.text).line_height(px(27.)).truncate())
                                            .child(
                                                row()
                                                    .gap(px(24.))
                                                    .child(
                                                        label(rule.kind.clone(), 14., p.muted).w(px(120.)).truncate(),
                                                    )
                                                    .child(
                                                        label(rule.proxy.clone(), 14., policy_color(&rule.proxy, p))
                                                            .truncate(),
                                                    ),
                                            ),
                                    )
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(rule_text.clone()))
                                    })
                            })
                            .collect()
                    })
                    .min_h_0()
                    .flex_1()
                    .w_full(),
                )
            })
    }

    pub(super) fn logs(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        let query = self.query(cx);
        let mut logs = state
            .logs
            .iter()
            .filter(|item| {
                (self.log_filter == 0 || log_level(&item.level) == self.log_filter)
                    && matches_query(&query, &[&item.level, &item.payload])
            })
            .map(Arc::clone)
            .collect::<Vec<_>>();
        if !self.oldest_logs {
            logs.reverse();
        }
        let count = logs.len();
        column()
            .size_full()
            .child(
                toolbar()
                    .child(filter_menu(
                        "levels",
                        &LEVELS,
                        self.log_filter,
                        |this, i| this.log_filter = i,
                        cx,
                    ))
                    .child(self.search_box(p).max_w_full()),
            )
            .when(count == 0, |body| {
                body.child(empty(
                    "subject",
                    if self.pause_logs {
                        "已暂停日志"
                    } else if query.is_empty() && self.log_filter == 0 {
                        "等待内核日志"
                    } else {
                        "没有匹配的日志"
                    },
                    p,
                ))
            })
            .when(count > 0, |body| {
                body.child(
                    uniform_list("logs", count, move |range, _, _| {
                        range
                            .map(|index| {
                                let entry = &logs[index];
                                let color = match log_level(&entry.level) {
                                    4 => p.danger,
                                    3 => rgb(0xfa8c16).into(),
                                    2 => p.blue,
                                    _ => p.muted,
                                };
                                let payload = entry.payload.clone();
                                row()
                                    .id(("log", index))
                                    .w_full()
                                    .h(px(44.))
                                    .gap(px(9.))
                                    .px(px(14.))
                                    .border_b_1()
                                    .border_color(p.divider)
                                    .cursor_pointer()
                                    .hover(move |line| line.bg(p.subtle))
                                    .child(
                                        label(date(Some(entry.time), "%H:%M:%S"), 13., p.muted)
                                            .w(px(65.))
                                            .font_family("Consolas"),
                                    )
                                    .child(row().w(px(70.)).child(badge(
                                        entry.level.clone(),
                                        color,
                                        color.opacity(0.12),
                                    )))
                                    .child(
                                        label(payload.clone(), 13., p.text)
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family("Consolas"),
                                    )
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()))
                                    })
                            })
                            .collect()
                    })
                    .min_h_0()
                    .flex_1()
                    .w_full(),
                )
            })
    }
}

pub(super) fn matches_query(query: &str, fields: &[&str]) -> bool {
    query.is_empty() || fields.iter().any(|field| field.to_lowercase().contains(query))
}
