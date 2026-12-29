use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{Arc, Weak},
};

use clash_verge_app::{Command, Mode, NodeSort, Rule, Snapshot, can_select, group, member_name};
use clash_verge_proxy_view::{ProxyGroupView, ProxyMemberRef, ProxyViewV1};
use gpui::{
    Bounds, Context, Div, InteractiveElement as _, ParentElement as _, Pixels, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, prelude::FluentBuilder as _, px,
    uniform_list,
};

use super::{
    Overlay, Workspace,
    home::latency,
    navigation::set_layout,
    style::{Palette, action, column, icon, label, row},
};
use crate::shell::{Shell, submit};

#[derive(Default)]
pub(super) struct Targets {
    rules: Weak<Vec<Rule>>,
    counts: HashMap<String, usize>,
    default: Option<String>,
}

fn selectable(group: &ProxyGroupView) -> bool {
    can_select(group) || group.proxy_type == "Fallback"
}

impl Targets {
    pub(super) fn refresh(&mut self, rules: &Arc<Vec<Rule>>) {
        if self.rules.as_ptr() == Arc::as_ptr(rules) {
            return;
        }
        self.rules = Arc::downgrade(rules);
        self.counts.clear();
        self.default = None;
        for rule in rules.iter() {
            if let Some(count) = self.counts.get_mut(&rule.proxy) {
                *count += 1;
            } else {
                self.counts.insert(rule.proxy.clone(), 1);
            }
            if self.default.is_none() && rule.kind.eq_ignore_ascii_case("match") {
                self.default = Some(rule.proxy.clone());
            }
        }
    }

    fn groups<'a>(&self, view: &'a ProxyViewV1) -> Vec<&'a ProxyGroupView> {
        let mut groups = view
            .groups
            .iter()
            .chain(&view.global)
            .filter(|g| g.hidden != Some(true) && selectable(g) && self.counts.contains_key(g.name.as_str()))
            .collect::<Vec<_>>();
        if groups.is_empty() {
            groups.extend(view.groups.iter().filter(|g| g.hidden != Some(true) && selectable(g)));
        }
        groups
    }

    pub(super) fn summary(&self, name: &str) -> Option<String> {
        self.counts.get(name).map(|count| {
            let prefix = if self.default.as_deref() == Some(name) {
                "默认 · "
            } else {
                ""
            };
            format!("{prefix}{count} 条规则")
        })
    }

    pub(super) fn selected<'a>(&self, state: &Snapshot, view: &'a ProxyViewV1) -> Option<&'a ProxyGroupView> {
        match state.mode {
            Mode::Global => view.global.as_ref(),
            Mode::Direct => view.global.as_ref().or_else(|| view.groups.first()),
            Mode::Rule => self.groups(view).into_iter().rev().max_by_key(|g| {
                (
                    g.name == state.home_group,
                    Some(g.name.as_str()) == self.default.as_deref(),
                    self.counts.get(g.name.as_str()),
                )
            }),
        }
    }
}

pub(super) fn levels<'a>(view: &'a ProxyViewV1, root: &'a ProxyGroupView) -> Vec<&'a ProxyGroupView> {
    let mut selected = root;
    let mut visited = HashSet::new();
    let mut chain = Vec::new();
    while visited.insert(selected.name.as_str()) {
        chain.push(selected);
        let Some(current) = selected.now.as_deref() else { break };
        if !selected
            .members
            .iter()
            .any(|m| matches!(m, ProxyMemberRef::Group{name} if name == current))
        {
            break;
        }
        let Some(next) = group(view, current).filter(|g| selectable(g)) else {
            break;
        };
        selected = next;
    }
    chain
}

pub(super) fn delay(state: &Snapshot, view: &ProxyViewV1, name: &str, member: &ProxyMemberRef) -> Option<u16> {
    member_delay(state.delay.as_deref().filter(|r| r.group == name), view, member)
}

pub(super) fn member_delay(
    report: Option<&clash_verge_app::DelayReport>,
    view: &ProxyViewV1,
    member: &ProxyMemberRef,
) -> Option<u16> {
    report
        .and_then(|r| r.results.get(member_name(member)).copied())
        .or_else(|| {
            match member {
                ProxyMemberRef::Node { record_id, .. } => view.records.get(record_id)?.history.last(),
                ProxyMemberRef::Group { name } => group(view, name)?.history.last(),
                ProxyMemberRef::Unresolved { .. } => None,
            }
            .map(|v| v.delay)
        })
}

pub(super) fn sort_button(sort: NodeSort, p: Palette) -> Stateful<Div> {
    let (icon, title, next) = match sort {
        NodeSort::Default => ("sort", "默认排序", NodeSort::Delay),
        NodeSort::Delay => ("clock", "按延迟排序", NodeSort::Name),
        NodeSort::Name => ("alphabet", "按名称排序", NodeSort::Default),
    };
    action("node-sort", icon, title, p).on_click(move |_, _, cx| set_layout(cx, |layout| layout.node_sort = next))
}

pub(super) fn sort_nodes(indexes: &mut [usize], state: &Snapshot, view: &ProxyViewV1, g: &ProxyGroupView) {
    match state.layout.node_sort {
        NodeSort::Default => (),
        NodeSort::Delay => indexes.sort_by_cached_key(|i| {
            delay(state, view, &g.name, &g.members[*i])
                .filter(|d| *d != 0)
                .unwrap_or(u16::MAX)
        }),
        NodeSort::Name => indexes.sort_by_cached_key(|i| member_name(&g.members[*i]).to_lowercase()),
    }
}

pub(super) struct Field<'a> {
    pub title: &'static str,
    pub value: &'a str,
    pub group: Option<&'a str>,
    pub enabled: bool,
    pub summary: Option<String>,
    pub delay: Option<u16>,
}

impl Field<'_> {
    pub(super) fn render(self, p: Palette, cx: &Context<Workspace>) -> Div {
        let anchor = Rc::new(Cell::new(Bounds::default()));
        let read = Rc::clone(&anchor);
        let target = self.group.map(str::to_owned);
        let id = SharedString::from(format!("home-select-{:?}", self.group));
        row()
            .min_w_0()
            .flex_1()
            .h(px(40.))
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(b) = bounds.first() {
                    anchor.set(*b);
                }
            })
            .child(
                row()
                    .relative()
                    .id(id)
                    .size_full()
                    .min_w_0()
                    .pl(px(13.))
                    .pr(px(5.))
                    .gap(px(5.))
                    .border_1()
                    .rounded(px(4.))
                    .border_color(p.outline)
                    .child(
                        label(self.title, 12., p.muted)
                            .bg(p.surface)
                            .absolute()
                            .left(px(10.))
                            .top(px(-10.))
                            .px(px(4.)),
                    )
                    .child(label(self.value.to_owned(), 15., p.text).min_w_0().flex_1().truncate())
                    .when_some(self.summary, |field, text| {
                        field.child(label(text, 12., p.muted).flex_shrink_0())
                    })
                    .when_some(self.delay, |field, d| field.child(latency(d, p)))
                    .child(icon("triangle-down", 22., p.text))
                    .when(!self.enabled, |el| el.opacity(0.6))
                    .when(self.enabled, |el| {
                        el.cursor_pointer()
                            .hover(move |e| e.border_color(p.text))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_picker(target.clone(), read.get(), window, cx)
                            }))
                    }),
            )
    }
}

struct Choice {
    value: String,
    summary: Option<String>,
    delay: Option<u16>,
}

pub(super) struct Picker {
    group: Option<String>,
    anchor: Bounds<Pixels>,
    choices: Arc<Vec<Choice>>,
    selected: Option<usize>,
    cursor: Option<usize>,
    scroll: UniformListScrollHandle,
    generation: u64,
}

impl Workspace {
    fn open_picker(
        &mut self,
        target: Option<String>,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &cx.global::<Shell>().state;
        let Some(view) = state.view.as_deref() else { return };
        let (choices, current): (Vec<Choice>, _) = if let Some(name) = target.as_deref() {
            let Some(g) = group(view, name).filter(|g| can_select(g)) else {
                return;
            };
            let mut indexes: Vec<_> = (0..g.members.len()).collect();
            sort_nodes(&mut indexes, state, view, g);
            (
                indexes
                    .into_iter()
                    .map(|i| &g.members[i])
                    .map(|m| Choice {
                        value: member_name(m).to_owned(),
                        summary: None,
                        delay: delay(state, view, name, m),
                    })
                    .collect(),
                g.now.as_deref(),
            )
        } else {
            (
                self.targets
                    .groups(view)
                    .iter()
                    .map(|g| Choice {
                        value: g.name.to_string(),
                        summary: self.targets.summary(&g.name),
                        delay: None,
                    })
                    .collect(),
                self.targets.selected(state, view).map(|g| g.name.as_str()),
            )
        };
        if choices.is_empty() {
            return;
        }
        let selected = choices.iter().position(|item| Some(item.value.as_str()) == current);
        let scroll = UniformListScrollHandle::new();
        if let Some(i) = selected {
            scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        self.open_overlay(
            Overlay::Picker(Picker {
                group: target,
                anchor,
                choices: Arc::new(choices),
                selected,
                cursor: None,
                scroll,
                generation: state.generation,
            }),
            window,
            cx,
        );
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Overlay::Picker(picker)) = self.overlay.take() else {
            return;
        };
        if let Some(item) = picker.choices.get(index)
            && Some(index) != picker.selected
        {
            let command = match picker.group {
                Some(group) => Command::Select {
                    group,
                    node: Some(item.value.clone()),
                },
                None => Command::SetHomeGroup(item.value.clone()),
            };
            submit(picker.generation, command, cx);
        }
        cx.notify();
    }

    pub(super) fn dialog_key(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.dismiss_dialog(cx);
        } else if let Some(Overlay::Picker(picker)) = &mut self.overlay {
            let n = picker.choices.len();
            let current = picker.cursor.or(picker.selected);
            let next = match key {
                "up" => current.unwrap_or(n).saturating_sub(1),
                "down" => current.map_or(0, |i| (i + 1).min(n - 1)),
                "home" => 0,
                "end" => n - 1,
                "enter" => {
                    self.choose(current.unwrap_or(0), cx);
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            };
            picker.cursor = Some(next);
            picker.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn picker(&self, picker: &Picker, window: &Window, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let choices = Arc::clone(&picker.choices);
        let selected = picker.selected;
        let cursor = picker.cursor;
        let owner = cx.weak_entity();
        let options = uniform_list("picker-list", choices.len(), move |range, _, _| {
            range
                .map(|i| {
                    let item = &choices[i];
                    let owner = owner.clone();
                    row()
                        .id(("choice", i))
                        .w_full()
                        .h(px(39.))
                        .px(px(14.))
                        .gap(px(8.))
                        .cursor_pointer()
                        .when(Some(i) == selected, |e| e.bg(p.pale))
                        .when(Some(i) == cursor, |e| e.bg(p.blue.opacity(0.18)))
                        .hover(move |e| e.bg(p.text.opacity(0.07)))
                        .child(label(item.value.clone(), 15., p.text).min_w_0().flex_1().truncate())
                        .when_some(item.summary.clone(), |e, s| e.child(label(s, 12., p.muted)))
                        .when_some(item.delay, |e, d| e.child(latency(d, p)))
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| this.choose(i, cx));
                        })
                })
                .collect()
        })
        .track_scroll(&picker.scroll)
        .w_full()
        .flex_1()
        .min_h_0();
        let area = window.viewport_size();
        let width = f32::from(picker.anchor.size.width)
            .max(190.)
            .min((f32::from(area.width) - 20.).max(0.));
        let left = f32::from(picker.anchor.origin.x).clamp(10., (f32::from(area.width) - width - 10.).max(10.));
        let top = f32::from(picker.anchor.origin.y);
        let below = top + f32::from(picker.anchor.size.height) + 3.;
        let height = (39. * picker.choices.len().min(8) as f32 + 12.).min(f32::from(area.height) - 20.);
        let max_top = f32::from(area.height) - height - 10.;
        let y = if below > max_top && top > height + 10. {
            top - height - 3.
        } else {
            below.min(max_top)
        };
        row()
            .id("picker-shade")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.overlay = None;
                cx.notify();
            }))
            .child(
                column()
                    .id("picker-menu")
                    .absolute()
                    .occlude()
                    .track_focus(&self.modal_focus)
                    .left(px(left))
                    .top(px(y.max(10.)))
                    .w(px(width))
                    .h(px(height))
                    .bg(p.surface)
                    .py(px(6.))
                    .rounded(px(5.))
                    .shadow_lg()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(options),
            )
    }
}
