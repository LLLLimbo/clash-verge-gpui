use std::sync::Arc;

use clash_verge_app::{Command, Snapshot, Status};
use gpui::{
    AppContext as _, Context, Div, Focusable as _, InteractiveElement as _, Modifiers, ParentElement as _,
    PathPromptOptions, StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{
    input::{Editor, EditorState, Input, InputEvent},
    menu::{ContextMenuExt as _, PopupMenuItem},
    scroll::ScrollableElement as _,
};

use super::{
    EditorBuffer, Overlay, Workspace,
    home::{date, progress},
    style::{Palette, action, badge, button, bytes, column, icon, label, outlined, panel, primary, row, strong},
};
use crate::shell::{Shell, submit};

#[derive(Clone)]
struct DragProfile {
    index: usize,
    generation: u64,
    name: String,
}

impl gpui::Render for DragProfile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let p = super::style::palette(cx);
        strong(self.name.clone(), 15., p.blue)
            .max_w(px(280.))
            .truncate()
            .p(px(14.))
            .rounded(px(7.))
            .bg(p.surface)
            .shadow_md()
    }
}

impl Workspace {
    fn editor(&mut self, state: &Snapshot, window: &mut Window, cx: &mut Context<Self>) -> &EditorBuffer {
        if state.status != Status::Starting
            && let Some(buffer) = &mut self.editor
            && !Arc::ptr_eq(&buffer.source, &state.source)
        {
            if buffer.source == state.source || buffer.editor.read(cx).value().as_ref() == state.source.as_ref() {
                buffer.source = Arc::clone(&state.source);
            } else {
                self.editor = None;
            }
        }
        if self.editor.is_none() {
            let text = cx
                .global::<Shell>()
                .draft
                .as_ref()
                .filter(|(source, _)| source == &state.source)
                .map_or_else(|| state.source.to_string(), |(_, text)| text.to_string());
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("yaml")
                    .line_number(true)
                    .searchable(true)
                    .soft_wrap(false)
                    .default_value(text)
            });
            let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(buffer) = &this.editor
                {
                    let text = editor.read(cx).value();
                    let shell = cx.global_mut::<Shell>();
                    if text.as_ref() == buffer.source.as_ref() {
                        shell.discard_draft();
                    } else {
                        shell.draft = Some((Arc::clone(&buffer.source), text));
                    }
                    cx.notify();
                }
            });
            self.editor = Some(EditorBuffer {
                editor,
                source: Arc::clone(&state.source),
                _subscription: subscription,
            });
        }
        self.editor.as_ref().expect("editor initialized")
    }

    pub(super) fn close_subscription(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.subscription_for.take().is_some() {
            cx.global_mut::<Shell>().subscription_error = None;
            self.subscription_link
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    pub(super) fn profile_tools(&self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Div {
        if self.editing_profile {
            return row().child(
                action("close-editor", "chevron-left", "返回订阅", p).on_click(cx.listener(|this, _, _, cx| {
                    this.editing_profile = false;
                    cx.notify();
                })),
            );
        }
        let generation = state.generation;
        let shell = cx.global::<Shell>();
        let idle = shell.pending == 0 && state.status != Status::Starting && shell.draft.is_none();
        if let Some(batch) = &self.batch_profiles {
            let active = state.active;
            let total = state.profiles.len();
            let count = batch.len();
            let all = count + 1 == total;
            return row()
                .gap(px(8.))
                .child(
                    action(
                        "select-all",
                        if all { "square-check" } else { "square" },
                        if all { "取消全选" } else { "全选" },
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(batch) = this.batch_profiles.as_mut() {
                            batch.clear();
                            if !all {
                                batch.extend((0..total).filter(|&i| i != active));
                            }
                        }
                        this.confirm_delete = None;
                        cx.notify();
                    })),
                )
                .child(
                    action("delete-selection", "trash-2", "删除所选配置", p)
                        .when(count == 0 || !idle, |item| item.opacity(0.4).cursor_default())
                        .when(count > 0 && idle, |item| {
                            item.on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_delete = this
                                    .batch_profiles
                                    .as_ref()
                                    .map(|batch| batch.iter().copied().collect());
                                cx.notify();
                            }))
                        }),
                )
                .child(
                    outlined("end-selection", "完成", p).on_click(cx.listener(|this, _, _, cx| {
                        this.batch_profiles = None;
                        this.confirm_delete = None;
                        cx.notify();
                    })),
                )
                .child(label(format!("已选择 {count} 项"), 13., p.muted));
        }
        let indexes = state
            .profile_info
            .iter()
            .enumerate()
            .filter(|(_, item)| item.host.is_some())
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let update = idle && !indexes.is_empty();
        let reactivate = idle && state.status == Status::Running;
        row()
            .gap(px(5.))
            .child(
                action("batch-profiles", "square", "批量操作", p)
                    .when(!idle || state.profiles.len() < 2, |b| b.opacity(0.45).cursor_default())
                    .when(idle && state.profiles.len() > 1, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.batch_profiles = Some(Default::default());
                            this.confirm_delete = None;
                            cx.notify();
                        }))
                    }),
            )
            .child(
                action("update-all", "refresh-cw", "更新全部订阅", p)
                    .when(!update, |b| b.opacity(0.45).cursor_default())
                    .when(update, |b| {
                        b.on_click(move |_, _, cx| {
                            submit(generation, Command::UpdateSubscriptions(indexes.clone()), cx)
                        })
                    }),
            )
            .child(
                action("runtime", "runtime", "查看运行配置", p)
                    .when(state.status != Status::Running, |b| b.opacity(0.45).cursor_default())
                    .when(state.status == Status::Running, |b| {
                        b.on_click(cx.listener(|this, _, window, cx| this.preview_runtime(window, cx)))
                    }),
            )
            .child(
                action("reactivate", "fire", "重新激活当前配置", p)
                    .when(!reactivate, |b| b.opacity(0.45).cursor_default())
                    .when(reactivate, |b| {
                        b.on_click(move |_, _, cx| submit(generation, Command::Restart, cx))
                    }),
            )
            .child(
                action("import-file", "folder", "导入本地配置", p)
                    .when(!idle, |b| b.opacity(0.45).cursor_default())
                    .when(idle, |b| b.on_click(move |_, _, cx| pick_profile(generation, cx))),
            )
    }

    fn preview_runtime(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = Arc::clone(&cx.global::<Shell>().state);
        self.open_overlay(Overlay::Runtime(None), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let source = cx.background_spawn(async move { state.runtime_yaml() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !matches!(this.overlay, Some(Overlay::Runtime(None))) {
                    return;
                }
                match source {
                    Ok(text) => {
                        let editor = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("yaml")
                                .line_number(true)
                                .searchable(true)
                                .soft_wrap(false)
                                .default_value(text)
                        });
                        this.overlay = Some(Overlay::Runtime(Some(editor)));
                    }
                    Err(error) => {
                        this.overlay = None;
                        cx.global_mut::<Shell>().message = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn profiles(
        &mut self,
        state: &Snapshot,
        width: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = cx.global::<Shell>().pending != 0 || state.status == Status::Starting;
        if !busy && self.subscription_for.is_some_and(|profile| profile != state.active) {
            self.close_subscription(window, cx);
        }
        if self.editing_profile {
            return self.profile_editor(state, width, p, window, cx);
        }
        if !busy {
            self.subscription_for = Some(state.active);
        }
        let dirty = cx.global::<Shell>().draft.is_some();
        let columns = if self.wide {
            (width as usize / 335).clamp(2, 4)
        } else {
            1
        };
        let generation = state.generation;
        let cards = state.profiles.chunks(columns).enumerate().map(|(line, names)| {
            row()
                .gap(px(10.))
                .items_stretch()
                .flex_shrink_0()
                .children(
                    names
                        .iter()
                        .enumerate()
                        .map(|(i, name)| self.profile_item(state, line * columns + i, name, !busy && !dirty, p, cx)),
                )
                .children((names.len()..columns).map(|_| column().min_w_0().flex_1()))
        });
        column()
            .size_full()
            .gap(px(10.))
            .when(!dirty && !busy && self.batch_profiles.is_none(), |body| {
                body.drag_over::<gpui::ExternalPaths>(move |v, _, _, _| {
                    v.border_2().border_color(p.blue).rounded(px(6.)).bg(p.pale)
                })
                .on_drop(move |files: &gpui::ExternalPaths, _, cx| match files.paths() {
                    [file]
                        if file
                            .extension()
                            .and_then(|v| v.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml")) =>
                    {
                        submit(generation, Command::ImportFile(file.clone()), cx)
                    }
                    _ => {
                        cx.global_mut::<Shell>().message = Some("请拖入一个 YAML 或 YML 配置文件".into());
                        cx.refresh_windows();
                    }
                })
            })
            .when(!dirty && self.batch_profiles.is_none(), |body| {
                body.child(self.subscription_form(busy, p, cx))
            })
            .when(dirty, |body| {
                body.child(
                    row()
                        .gap(px(10.))
                        .justify_between()
                        .child(label("当前配置有未保存的更改", 14., p.muted))
                        .child(
                            outlined("continue-edit", "继续编辑", p).on_click(cx.listener(|this, _, _, cx| {
                                this.editing_profile = true;
                                cx.notify();
                            })),
                        ),
                )
            })
            .when_some(self.confirm_delete.as_deref(), |body, i| {
                body.child(self.confirm_removal(state, i, p, cx))
            })
            .child(
                column()
                    .id("profiles")
                    .gap(px(10.))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .children(cards),
            )
    }

    fn profile_item(
        &self,
        state: &Snapshot,
        index: usize,
        name: &str,
        idle: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let info = state.profile_info.get(index);
        let host = info.and_then(|v| v.host.as_deref());
        let usage = info.and_then(|v| v.usage);
        let active = state.active == index;
        let generation = state.generation;
        let batch = self.batch_profiles.as_ref();
        let selected = batch.is_some_and(|items| items.contains(&index));
        let owner = cx.weak_entity();
        let available = idle && batch.is_none();
        let remote = host.is_some();
        let title = row()
            .gap(px(6.))
            .when(batch.is_some(), |line| {
                line.child(icon(
                    if selected { "square-check" } else { "square" },
                    22.,
                    if active {
                        p.border
                    } else if selected {
                        p.blue
                    } else {
                        p.muted
                    },
                ))
            })
            .child(
                strong(name.to_owned(), 16., if active { p.blue } else { p.text })
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .when(active && batch.is_some(), |line| {
                line.child(label("使用中", 12., p.muted))
            })
            .when(batch.is_none() && idle && host.is_some(), |line| {
                line.child(
                    action(("update", index), "refresh-cw", "更新订阅", p).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        submit(generation, Command::UpdateSubscriptions(vec![index]), cx);
                    }),
                )
            })
            .when(active && batch.is_none(), |line| {
                line.child(
                    action(("edit", index), "pencil", "编辑配置", p).on_click(cx.listener(|this, _, _, cx| {
                        this.editing_profile = true;
                        cx.notify();
                    })),
                )
            })
            .when(!active && idle && batch.is_none(), |line| {
                line.child(
                    action(("remove", index), "trash-2", "删除配置", p).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.confirm_delete = Some(vec![index]);
                        cx.notify();
                    })),
                )
            });
        column().min_w_0().flex_1().child(
            panel(p)
                .id(("profile", index))
                .size_full()
                .px(px(14.))
                .py(px(10.))
                .gap(px(7.))
                .border_l_4()
                .border_color(if active || selected { p.blue } else { p.surface })
                .when(selected, |view| view.bg(p.pale))
                .when(!active && idle, |item| {
                    item.cursor_pointer()
                        .hover(move |q| q.bg(p.subtle))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_delete = None;
                            if let Some(items) = this.batch_profiles.as_mut() {
                                if !items.remove(&index) {
                                    items.insert(index);
                                }
                                cx.notify();
                            } else {
                                submit(generation, Command::ActivateProfile(index), cx);
                            }
                        }))
                })
                .child(title)
                .child(
                    row()
                        .gap(px(9.))
                        .child(
                            label(host.unwrap_or("本地文件").to_owned(), 13., p.muted)
                                .min_w_0()
                                .flex_1()
                                .truncate(),
                        )
                        .child(label(
                            date(info.and_then(|v| v.updated), "%Y-%m-%d %H:%M"),
                            12.,
                            p.muted,
                        )),
                )
                .when_some(info.and_then(|info| info.description.as_ref()), |card, text| {
                    card.child(label(text.to_string(), 13., p.muted).truncate())
                })
                .when_some(usage, |card, u| {
                    card.child(progress(u.used, u.total, p)).child(
                        row()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                label(
                                    format!(
                                        "{} / {}",
                                        bytes(u.used),
                                        if u.total == 0 { "不限".into() } else { bytes(u.total) }
                                    ),
                                    12.,
                                    p.muted,
                                )
                                .min_w_0()
                                .truncate(),
                            )
                            .child(label(
                                if u.expire > 0 {
                                    format!("{} 到期", date(Some(u.expire), "%Y-%m-%d"))
                                } else {
                                    "长期有效".to_owned()
                                },
                                12.,
                                p.muted,
                            )),
                    )
                })
                .when(idle && batch.is_none(), |card| {
                    card.on_drag(
                        DragProfile {
                            index,
                            generation,
                            name: name.to_owned(),
                        },
                        |from, _, _, cx| cx.new(|_| from.clone()),
                    )
                    .drag_over::<DragProfile>(move |view, _, _, _| view.bg(p.pale).border_t_2().border_color(p.blue))
                    .on_drop(move |drag: &DragProfile, _, cx| {
                        if drag.index != index && drag.generation == generation {
                            submit(
                                generation,
                                Command::MoveProfile {
                                    from: drag.index,
                                    to: index,
                                },
                                cx,
                            );
                        }
                    })
                })
                .context_menu(move |menu, _, _| {
                    if !available {
                        return menu;
                    }
                    let info_owner = owner.clone();
                    let edit_owner = owner.clone();
                    let remove_owner = owner.clone();
                    let menu = menu
                        .item(PopupMenuItem::new("使用").disabled(active).on_click(move |_, _, cx| {
                            submit(generation, Command::ActivateProfile(index), cx);
                        }))
                        .item(PopupMenuItem::new("编辑信息").on_click(move |_, window, cx| {
                            let _ = info_owner.update(cx, |this, cx| {
                                if generation == cx.global::<Shell>().state.generation {
                                    this.open_profile_form(Some(index), window, cx);
                                }
                            });
                        }));
                    let menu = if active {
                        menu.item(PopupMenuItem::new("编辑文件").on_click(move |_, _, cx| {
                            let _ = edit_owner.update(cx, |this, cx| {
                                if generation == cx.global::<Shell>().state.generation {
                                    this.editing_profile = true;
                                    cx.notify();
                                }
                            });
                        }))
                    } else {
                        menu
                    };
                    let menu = if remote {
                        menu.item(PopupMenuItem::new("更新").on_click(move |_, _, cx| {
                            submit(generation, Command::UpdateSubscriptions(vec![index]), cx);
                        }))
                    } else {
                        menu
                    };
                    menu.separator()
                        .item(PopupMenuItem::new("删除").disabled(active).on_click(move |_, _, cx| {
                            let _ = remove_owner.update(cx, |this, cx| {
                                if generation == cx.global::<Shell>().state.generation {
                                    this.confirm_delete = Some(vec![index]);
                                    cx.notify();
                                }
                            });
                        }))
                }),
        )
    }

    fn profile_editor(
        &mut self,
        state: &Snapshot,
        width: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let generation = state.generation;
        let editor = self.editor(state, window, cx).editor.clone();
        let dirty = cx.global::<Shell>().draft.is_some();
        let save = editor.clone();
        let shortcut = editor.clone();
        let busy = cx.global::<Shell>().pending != 0 || state.status == Status::Starting;
        let compact = width < 585.;
        let toolbar = row()
            .flex_shrink_0()
            .gap(px(9.))
            .justify_between()
            .child(
                row()
                    .gap(px(9.))
                    .child(badge("YAML", p.blue, p.pale))
                    .when(dirty, |line| {
                        line.child(label(
                            if compact {
                                "未保存"
                            } else {
                                "未保存    Ctrl + S 保存并应用"
                            },
                            12.,
                            p.danger,
                        ))
                    })
                    .when(!dirty && !compact, |line| {
                        line.child(label("Ctrl + F 查找与替换", 12., p.muted))
                    }),
            )
            .child(row().gap(px(8.)).when(dirty && !busy, |line| {
                line.child(
                    button("reset", "undo-2", "还原", p).on_click(cx.listener(|this, _, _, cx| {
                        cx.global_mut::<Shell>().discard_draft();
                        this.editor = None;
                        cx.notify();
                    })),
                )
                .child(primary("save", "check", "保存并应用").on_click(move |_, _, cx| {
                    submit(generation, Command::SaveProfile(save.read(cx).value().to_string()), cx);
                }))
            }));
        column()
            .size_full()
            .when(dirty && !busy, |body| {
                body.capture_key_down(move |event, _, cx| {
                    if event.keystroke.modifiers == Modifiers::control() && event.keystroke.key == "s" {
                        cx.stop_propagation();
                        if !event.is_held {
                            submit(
                                generation,
                                Command::SaveProfile(shortcut.read(cx).value().to_string()),
                                cx,
                            );
                        }
                    }
                })
            })
            .gap(px(12.))
            .when(!state.excluded.is_empty(), |body| {
                body.child(
                    label(format!("未启用的字段    {}", state.excluded.join("、")), 12., p.muted)
                        .truncate()
                        .flex_shrink_0(),
                )
            })
            .child(toolbar)
            .child(
                panel(p)
                    .min_h_0()
                    .flex_1()
                    .child(Editor::new(&editor).bordered(false).h(relative(1.)).disabled(busy)),
            )
    }

    pub(super) fn download_subscription(&self, cx: &mut Context<Self>) {
        let shell = cx.global::<Shell>();
        if shell.pending != 0
            || shell.state.status == Status::Starting
            || shell.draft.is_some()
            || self.subscription_for != Some(shell.state.active)
        {
            return;
        }
        let generation = shell.state.generation;
        let url = self.subscription_link.read(cx).value();
        if url.trim().is_empty() {
            cx.global_mut::<Shell>().subscription_error = Some("请先粘贴订阅地址".into());
            cx.notify();
            return;
        }
        submit(generation, Command::Subscribe(url.to_string()), cx);
    }

    fn subscription_form(&self, busy: bool, p: Palette, cx: &Context<Self>) -> Div {
        let empty = self.subscription_link.read(cx).value().trim().is_empty();
        let button = |id: &'static str, title: &'static str, enabled| {
            row()
                .id(id)
                .flex_shrink_0()
                .min_w(px(64.))
                .h(px(33.))
                .px(px(10.))
                .rounded(px(6.))
                .justify_center()
                .bg(p.blue)
                .child(strong(title, 14., gpui::white()))
                .when(enabled, |b| {
                    b.cursor_pointer().hover(move |item| item.bg(p.blue.opacity(0.85)))
                })
                .when(!enabled, |b| b.opacity(0.45))
        };
        let line = row()
            .w_full()
            .h(px(36.))
            .gap(px(8.))
            .child(
                row().min_w_0().flex_1().child(
                    Input::new(&self.subscription_link)
                        .cleanable(!busy)
                        .disabled(busy)
                        .when(!busy && empty, |input| {
                            input.suffix(action("paste-link", "paste", "粘贴订阅链接", p).size(px(25.)).on_click(
                                cx.listener(|this, _, window, cx| {
                                    if let Some(value) = cx.read_from_clipboard().and_then(|item| item.text()) {
                                        this.subscription_link.update(cx, |input, cx| {
                                            input.set_value(value.trim().to_owned(), window, cx)
                                        });
                                        window.focus(&this.subscription_link.focus_handle(cx), cx);
                                    }
                                }),
                            ))
                        }),
                ),
            )
            .child(
                button("download", if busy { "处理中…" } else { "导入" }, !busy && !empty).when(!busy && !empty, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.download_subscription(cx)))
                }),
            )
            .child(button("new", "新建", !busy).when(!busy, |b| {
                b.on_click(cx.listener(|this, _, window, cx| this.open_profile_form(None, window, cx)))
            }));
        column().gap(px(6.)).flex_shrink_0().child(line).when_some(
            cx.global::<Shell>()
                .subscription_error
                .clone()
                .filter(|_| !matches!(self.overlay, Some(Overlay::Profile(_)))),
            |body, message| {
                body.child(
                    label(message, 12., p.danger)
                        .id("subscription-error")
                        .max_h(px(76.))
                        .overflow_y_scroll(),
                )
            },
        )
    }

    fn confirm_removal(&self, state: &Snapshot, indexes: &[usize], p: Palette, cx: &Context<Self>) -> Div {
        let generation = state.generation;
        let prompt = match indexes {
            [index] => format!(
                "移除配置“{}”？",
                state.profiles.get(*index).cloned().unwrap_or_default()
            ),
            _ => format!("移除所选的 {} 个配置？", indexes.len()),
        };
        let indexes = indexes.to_vec();
        row()
            .gap(px(9.))
            .bg(p.blush)
            .rounded(px(10.))
            .p(px(9.))
            .flex_shrink_0()
            .child(label(prompt, 12., p.danger).min_w_0().flex_1().truncate())
            .child(button("cancel", "x", "取消", p).on_click(cx.listener(|this, _, _, cx| {
                this.confirm_delete = None;
                cx.notify();
            })))
            .child(
                button("delete", "trash", "移除", p).on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm_delete = None;
                    submit(generation, Command::RemoveProfiles(indexes.clone()), cx);
                })),
            )
    }
}

fn pick_profile(generation: u64, cx: &gpui::App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("导入 YAML 配置".into()),
    });
    cx.spawn(async move |cx| {
        let result = paths.await;
        cx.update(|cx| match result {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    submit(generation, Command::ImportFile(path), cx);
                }
            }
            Ok(Ok(None)) => {}
            _ => {
                cx.global_mut::<Shell>().message = Some("无法打开文件选择器".to_owned());
                cx.refresh_windows();
            }
        });
    })
    .detach();
}
