use std::sync::Arc;

use clash_verge_app::{Command, Connection, Layout, Snapshot};
use gpui::{
    AppContext as _, ClipboardItem, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::scroll::ScrollableElement as _;

use super::{
    Overlay, Workspace,
    lists::{filter_menu, matches_query, toolbar},
    navigation::set_layout,
    style::{Palette, action, bytes, column, empty, icon, label, outlined, row, solid, strong},
};
use crate::shell::submit;

const SORTS: [&str; 6] = ["默认", "最近连接", "下载速度", "上传速度", "下载量", "上传量"];
const NETWORK: [&str; 3] = ["All", "TCP", "UDP"];
const FIELDS: [(&str, f32, usize); 12] = [
    ("主机", 180., 0),
    ("已下载", 96., 4),
    ("已上传", 96., 5),
    ("下载速度", 96., 2),
    ("上传速度", 96., 3),
    ("链路", 280., 0),
    ("规则", 220., 0),
    ("进程", 180., 0),
    ("连接时间", 100., 1),
    ("源地址", 160., 0),
    ("目标地址", 160., 0),
    ("类型", 120., 0),
];

fn column_order(layout: &Layout) -> [u8; 12] {
    let mut sorted = layout.column_order;
    sorted.sort_unstable();
    let default = Layout::default().column_order;
    if sorted == default {
        layout.column_order
    } else {
        default
    }
}

fn visible_columns(layout: &Layout) -> Vec<usize> {
    let mut fields: Vec<_> = column_order(layout)
        .into_iter()
        .map(usize::from)
        .filter(|i| layout.columns[*i])
        .collect();
    if fields.is_empty() {
        fields.push(0);
    }
    fields
}

fn relative_time(time: &str) -> String {
    let Ok(then) = chrono::DateTime::parse_from_rfc3339(time) else {
        return String::new();
    };
    let secs = chrono::Utc::now().timestamp().saturating_sub(then.timestamp()).max(0);
    match secs {
        0..=1 => "刚刚".into(),
        2..=59 => format!("{secs} 秒前"),
        60..=3599 => format!("{} 分钟前", secs / 60),
        3600..=86399 => format!("{} 小时前", secs / 3600),
        _ => format!("{} 天前", secs / 86400),
    }
}

fn chain(item: &Connection) -> String {
    item.chains
        .iter()
        .rev()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" / ")
}

fn destination(item: &Connection) -> &str {
    let meta = &item.metadata;
    if meta.destination_ip.is_empty() {
        &meta.remote_destination
    } else {
        &meta.destination_ip
    }
}

fn field_text(item: &Connection, i: usize) -> String {
    let meta = &item.metadata;
    match i {
        0 => host_port(item),
        1 => bytes(item.download),
        2 => bytes(item.upload),
        3 => format!("{}/s", bytes(item.download_speed)),
        4 => format!("{}/s", bytes(item.upload_speed)),
        5 => chain(item),
        6 if item.rule_payload.is_empty() => item.rule.clone(),
        6 => format!("{}({})", item.rule, item.rule_payload),
        7 if meta.process.is_empty() => meta.process_path.clone(),
        7 => meta.process.clone(),
        8 => relative_time(&item.start),
        9 => endpoint(&meta.source_ip, &meta.source_port),
        10 => endpoint(destination(item), &meta.destination_port),
        _ => format!("{}({})", meta.kind, meta.network),
    }
}

#[derive(Clone, Copy)]
struct DragField(usize);

impl Render for DragField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = super::style::palette(cx);
        strong(FIELDS[self.0].0, 14., p.blue)
            .p(px(10.))
            .bg(p.surface)
            .rounded(px(5.))
            .shadow_md()
    }
}

impl Workspace {
    pub(super) fn column_settings(&self, draft: Layout, p: Palette, cx: &Context<Self>) -> Div {
        let order = column_order(&draft);
        let lines = order.into_iter().enumerate().map(|(pos, id)| {
            let i = usize::from(id);
            let enabled = draft.columns[i];
            row()
                .id(("column", i))
                .h(px(39.))
                .w_full()
                .px(px(18.))
                .gap(px(12.))
                .flex_shrink_0()
                .cursor_pointer()
                .hover(move |v| v.bg(p.subtle))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Overlay::Columns(cols)) = &mut this.overlay
                        && (!cols.columns[i] || cols.columns.iter().filter(|v| **v).count() > 1)
                    {
                        cols.columns[i] = !cols.columns[i];
                        cx.notify();
                    }
                }))
                .child(icon(
                    if enabled { "square-check" } else { "square" },
                    21.,
                    if enabled { p.blue } else { p.muted },
                ))
                .child(label(FIELDS[i].0, 15., p.text).min_w_0().flex_1())
                .child(icon("drag", 20., p.muted))
                .on_drag(DragField(i), |from, _, _, cx| cx.new(|_| *from))
                .drag_over::<DragField>(move |v, _, _, _| v.border_t_2().border_color(p.blue).bg(p.pale))
                .on_drop(cx.listener(move |this, from: &DragField, _, cx| {
                    if let Some(Overlay::Columns(cols)) = &mut this.overlay {
                        let mut seq = order;
                        if let Some(start) = seq.iter().position(|id| usize::from(*id) == from.0) {
                            if start < pos {
                                seq[start..=pos].rotate_left(1);
                            } else {
                                seq[pos..=start].rotate_right(1);
                            }
                            cols.column_order = seq;
                            cx.notify();
                        }
                    }
                }))
        });
        column()
            .min_h_0()
            .flex_1()
            .child(
                column()
                    .id("columns")
                    .flex_1()
                    .min_h_0()
                    .children(lines)
                    .overflow_y_scrollbar(),
            )
            .child(
                row()
                    .px(px(18.))
                    .h(px(60.))
                    .gap(px(10.))
                    .flex_shrink_0()
                    .child(
                        outlined("reset-columns", "恢复默认", p).on_click(cx.listener(|this, _, _, cx| {
                            this.overlay = Some(Overlay::Columns(Layout::default()));
                            cx.notify();
                        })),
                    )
                    .child(row().flex_1())
                    .child(
                        outlined("cancel-columns", "取消", p).on_click(cx.listener(|this, _, _, cx| {
                            this.overlay = None;
                            cx.notify();
                        })),
                    )
                    .child(
                        solid("save-columns", "保存", p).on_click(cx.listener(move |this, _, _, cx| {
                            set_layout(cx, |layout| {
                                layout.columns = draft.columns;
                                layout.column_order = order;
                            });
                            this.overlay = None;
                            cx.notify();
                        })),
                    ),
            )
    }

    fn table_header(&self, fields: &[usize], p: Palette, cx: &Context<Self>) -> Div {
        let sorted = self.connection_order;
        let ascending = self.ascending;
        row()
            .h(px(39.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .flex_shrink_0()
            .children(fields.iter().map(|&i| {
                let (title, width, key) = FIELDS[i];
                row()
                    .id(("heading", i))
                    .w(px(width))
                    .flex_shrink_0()
                    .h_full()
                    .px(px(10.))
                    .gap(px(3.))
                    .when(key != 0, |v| {
                        v.cursor_pointer()
                            .hover(move |v| v.bg(p.pale))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if key != sorted {
                                    this.connection_order = key;
                                    this.ascending = false;
                                } else if ascending {
                                    this.connection_order = 0;
                                    this.ascending = false;
                                } else {
                                    this.ascending = true;
                                }
                                cx.notify();
                            }))
                    })
                    .when(key != 0 && key == sorted, |v| {
                        v.child(icon(if ascending { "arrow-up" } else { "arrow-down" }, 13., p.blue))
                    })
                    .child(label(title, 13., p.text).min_w_0().truncate())
            }))
    }
    pub(super) fn connections(&self, state: &Snapshot, width: f32, p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let query = self.query(cx);
        let closed = self.showing_closed;
        let layout = state.layout;
        let table = layout.table;
        let network = NETWORK[self.connection_network];
        let matches = |item: &&Arc<Connection>| {
            (network == "All" || item.metadata.network.eq_ignore_ascii_case(network))
                && matches_connection(&query, item)
        };
        let mut items: Vec<_> = if closed {
            state.closed.iter().filter(matches).map(Arc::clone).collect()
        } else {
            state.connections.iter().filter(matches).map(Arc::clone).collect()
        };
        let order = self.connection_order;
        if order != 0 {
            items.sort_unstable_by(|a, b| {
                let result = match order {
                    1 => a.start.cmp(&b.start),
                    2 => a.download_speed.cmp(&b.download_speed),
                    3 => a.upload_speed.cmp(&b.upload_speed),
                    4 => a.download.cmp(&b.download),
                    _ => a.upload.cmp(&b.upload),
                };
                if self.ascending { result } else { result.reverse() }
            });
        }
        let count = items.len();
        let tabs = [
            (false, "活跃", state.connections.len()),
            (true, "已关闭", state.closed.len()),
        ];
        let controls = toolbar()
            .child(
                row()
                    .border_1()
                    .border_color(p.blue.opacity(0.5))
                    .overflow_hidden()
                    .rounded(px(5.))
                    .flex_shrink_0()
                    .children(tabs.map(|(value, text, size)| {
                        row()
                            .id(text)
                            .cursor_pointer()
                            .px(px(9.))
                            .h(px(30.))
                            .when(closed == value, |tab| tab.bg(p.blue))
                            .child(label(
                                format!("{text}  {size}"),
                                13.,
                                if closed == value { gpui::white() } else { p.blue },
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.showing_closed = value;
                                cx.notify();
                            }))
                    })),
            )
            .when(!table && width > 495., |tools| {
                tools.child(filter_menu(
                    "sort-connections",
                    &SORTS,
                    order,
                    |this, i| {
                        this.connection_order = i;
                        this.ascending = false;
                    },
                    cx,
                ))
            })
            .child(filter_menu(
                "network-filter",
                &NETWORK,
                self.connection_network,
                |this, i| this.connection_network = i,
                cx,
            ))
            .child(self.search_box(p).max_w_full())
            .when(table, |tools| {
                tools.child(action("columns", "columns", "列设置", p).on_click(
                    cx.listener(move |this, _, window, cx| this.open_overlay(Overlay::Columns(layout), window, cx)),
                ))
            });
        let mut body = column().relative().size_full().child(controls);
        if count == 0 {
            return body.child(empty(
                "connection",
                if !query.is_empty() || self.connection_network != 0 {
                    "没有匹配的连接"
                } else if closed {
                    "暂无已关闭的连接"
                } else {
                    "当前没有活动连接"
                },
                p,
            ));
        }
        let fields = visible_columns(&layout);
        let header = table.then(|| self.table_header(&fields, p, cx));
        let extent = fields.iter().map(|&i| FIELDS[i].1).sum::<f32>() + if closed { 0. } else { 44. };
        let owner = cx.weak_entity();
        let lines = uniform_list(
            if table { "connection-table" } else { "connections" },
            count,
            move |range, _, _| {
                range
                    .map(|index| {
                        let item = Arc::clone(&items[index]);
                        let owner = owner.clone();
                        let line = if table {
                            table_row(&item, &fields, closed, generation, p)
                        } else {
                            connection_row(&item, closed, generation, width, p)
                        };
                        line.id(("connection", index))
                            .cursor_pointer()
                            .hover(move |v| v.bg(p.text.opacity(0.04)))
                            .on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.open_overlay(Overlay::Connection(Arc::clone(&item)), window, cx)
                                });
                            })
                    })
                    .collect()
            },
        )
        .min_h_0()
        .flex_1()
        .w_full();
        if let Some(header) = header {
            body = body.child(
                column()
                    .id("connection-scroll-x")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        column()
                            .w(px(extent.max(width)))
                            .h_full()
                            .flex_shrink_0()
                            .child(header)
                            .child(lines),
                    )
                    .overflow_x_scrollbar(),
            );
        } else {
            body = body.child(lines);
        }
        body.when(closed, |body| {
            body.child(
                row().absolute().bottom(px(20.)).right(px(20.)).shadow_md().child(
                    solid("clear-closed", "清空", p)
                        .rounded_full()
                        .child(icon("trash-2", 18., gpui::white()))
                        .on_click(move |_, _, cx| submit(generation, Command::ClearClosed, cx)),
                ),
            )
        })
    }
}

fn table_row(item: &Connection, fields: &[usize], closed: bool, generation: u64, p: Palette) -> Div {
    row()
        .w_full()
        .h(px(39.))
        .border_b_1()
        .border_color(p.divider)
        .children(fields.iter().map(|&i| {
            label(field_text(item, i), 13., p.text)
                .w(px(FIELDS[i].1))
                .flex_shrink_0()
                .px(px(10.))
                .truncate()
                .when(matches!(i, 1..=4 | 8), |v| v.text_right())
        }))
        .when(!closed, |line| line.child(disconnect(item, generation, p)))
}

fn connection_row(item: &Connection, closed: bool, generation: u64, width: f32, p: Palette) -> Div {
    let meta = &item.metadata;
    let traffic = if !closed && (item.upload_speed >= 100 || item.download_speed >= 100) {
        format!("{} / {}", field_text(item, 4), field_text(item, 3))
    } else {
        String::new()
    };
    let tags = [
        meta.network.clone(),
        meta.kind.clone(),
        field_text(item, 7),
        chain(item),
        relative_time(&item.start),
        traffic,
    ];
    let small = width < 550.;
    let mut line = column()
        .min_w_0()
        .flex_1()
        .gap(px(4.))
        .child(label(host_port(item), 14., p.text).min_w_0().truncate());
    let split = if small { 3 } else { tags.len() };
    let chip = |text: &String| {
        label(text.clone(), 10., p.text)
            .line_height(px(14.))
            .min_w_0()
            .truncate()
            .px(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(p.muted.opacity(0.4))
    };
    for group in tags.chunks(split) {
        line = line.child(
            row()
                .gap(px(4.))
                .min_w_0()
                .children(group.iter().filter(|s| !s.is_empty()).map(chip)),
        );
    }
    row()
        .w_full()
        .h(px(if small { 76. } else { 56. }))
        .gap(px(8.))
        .pl(px(12.))
        .pr(px(8.))
        .border_b_1()
        .border_color(p.divider)
        .child(line)
        .when(!closed, |row| row.child(disconnect(item, generation, p)))
}
fn host_port(item: &Connection) -> String {
    let meta = &item.metadata;
    let host = if meta.host.is_empty() {
        destination(item)
    } else {
        &meta.host
    };
    endpoint(host, &meta.destination_port)
}

fn disconnect(item: &Connection, generation: u64, p: Palette) -> gpui::Stateful<Div> {
    let id = item.id.clone();
    action(gpui::SharedString::from(id.clone()), "x", "关闭连接", p).on_click(move |_, _, cx| {
        cx.stop_propagation();
        submit(generation, Command::CloseConnection(Some(id.clone())), cx);
    })
}

fn matches_connection(query: &str, item: &Connection) -> bool {
    let meta = &item.metadata;
    matches_query(
        query,
        &[
            &meta.host,
            &meta.destination_ip,
            &meta.remote_destination,
            &meta.source_ip,
            &meta.source_port,
            &meta.destination_port,
            &meta.process_path,
            &item.rule_payload,
            &meta.process,
            &item.rule,
            &meta.network,
        ],
    ) || item.chains.iter().any(|chain| chain.to_lowercase().contains(query))
}

pub(super) fn connection_details(state: &Snapshot, selected: &Connection, p: Palette) -> Div {
    let active = state.connections.iter().find(|item| item.id == selected.id);
    let item = active
        .or_else(|| state.closed.iter().find(|item| item.id == selected.id))
        .map_or(selected, Arc::as_ref);
    let meta = &item.metadata;
    let started = chrono::DateTime::parse_from_rfc3339(&item.start).map_or_else(
        |_| item.start.clone(),
        |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string(),
    );
    let net = format!("{}  {}", meta.kind, meta.network.to_uppercase());
    let fields = [
        ("主机", host_port(item)),
        ("进程", meta.process.clone()),
        ("进程路径", meta.process_path.clone()),
        ("类型", net),
        ("源地址", endpoint(&meta.source_ip, &meta.source_port)),
        ("目标地址", field_text(item, 10)),
        ("规则", field_text(item, 6)),
        ("链路", chain(item)),
        ("连接时间", started),
        ("下载量", bytes(item.download)),
        ("上传量", bytes(item.upload)),
    ];
    column()
        .min_h_0()
        .flex_1()
        .px(px(18.))
        .pb(px(16.))
        .child(
            column()
                .id("connection-info")
                .min_h_0()
                .flex_1()
                .children(
                    fields
                        .into_iter()
                        .enumerate()
                        .filter(|(_, (_, value))| !value.trim().is_empty())
                        .map(|(i, (name, value))| {
                            row()
                                .id(("detail", i))
                                .gap(px(8.))
                                .min_h(px(41.))
                                .flex_shrink_0()
                                .py(px(6.))
                                .px(px(4.))
                                .cursor_pointer()
                                .border_b_1()
                                .border_color(p.divider)
                                .hover(move |line| line.bg(p.subtle))
                                .child(label(name, 14., p.muted).w(px(82.)).flex_shrink_0())
                                .child(label(value.clone(), 14., p.text).min_w_0().flex_1())
                                .child(icon("copy", 15., p.muted))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
                                })
                        }),
                )
                .overflow_y_scrollbar(),
        )
        .child(
            row()
                .flex_shrink_0()
                .pt(px(12.))
                .gap(px(9.))
                .justify_end()
                .child(label(
                    if active.is_some() { "活跃" } else { "已关闭" },
                    14.,
                    if active.is_some() { p.green } else { p.muted },
                ))
                .when_some(active, |line, item| line.child(disconnect(item, state.generation, p))),
        )
}

fn endpoint(host: &str, port: &str) -> String {
    if port.is_empty() || host.is_empty() {
        host.to_owned()
    } else if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}
