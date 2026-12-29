use std::sync::Arc;

use clash_verge_app::{Command, ProfileInput, Status};
use gpui::{
    AppContext as _, Context, Div, Entity, Focusable as _, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};

use super::{
    Overlay, Workspace,
    style::{Palette, column, icon, label, outlined, row, solid, strong},
};
use crate::shell::{Shell, submit};

pub(super) struct ProfileForm {
    pub index: Option<usize>,
    pub remote: bool,
    name: Entity<InputState>,
    description: Entity<InputState>,
    url: Entity<InputState>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Workspace {
    pub(super) fn open_profile_form(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let state = Arc::clone(&cx.global::<Shell>().state);
        let profile = index.and_then(|i| state.profile_info.get(i));
        if index.is_some() && profile.is_none() {
            return;
        }
        let remote = profile.is_none_or(|item| item.host.is_some());
        let current = index.and_then(|i| state.profiles.get(i)).cloned().unwrap_or_default();
        let notes = profile
            .and_then(|item| item.description.as_deref())
            .unwrap_or_default()
            .to_owned();
        let url_hint = profile
            .and_then(|item| item.host.as_ref())
            .map_or_else(|| "订阅文件链接".to_owned(), |host| format!("{host} · 留空保留原链接"));
        let initial = if index.is_none() {
            self.subscription_link.read(cx).value().to_string()
        } else {
            String::new()
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("配置名称")
                .default_value(current)
        });
        let description = cx.new(|cx| InputState::new(window, cx).placeholder("可选").default_value(notes));
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(url_hint)
                .default_value(initial)
                .masked(true)
        });
        let subscriptions = [&name, &description, &url]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::PressEnter { .. } => this.save_profile_info(cx),
                    InputEvent::Change => {
                        cx.global_mut::<Shell>().subscription_error = None;
                        cx.notify();
                    }
                    _ => {}
                })
            })
            .collect();
        self.confirm_delete = None;
        cx.global_mut::<Shell>().subscription_error = None;
        let focus = if remote && index.is_none() {
            url.focus_handle(cx)
        } else {
            name.focus_handle(cx)
        };
        self.open_overlay(
            Overlay::Profile(ProfileForm {
                index,
                remote,
                name,
                description,
                url,
                _subscriptions: subscriptions,
            }),
            window,
            cx,
        );
        window.focus(&focus, cx);
    }

    fn save_profile_info(&self, cx: &mut Context<Self>) {
        let Some(Overlay::Profile(form)) = &self.overlay else {
            return;
        };
        let shell = cx.global::<Shell>();
        if shell.pending != 0 || shell.draft.is_some() || shell.state.status == Status::Starting {
            return;
        }
        let generation = shell.state.generation;
        let name = form.name.read(cx).value().trim().to_owned();
        let description = form.description.read(cx).value().trim().to_owned();
        let url = form.url.read(cx).value().trim().to_owned();
        let missing_link = form.remote && form.index.is_none() && url.is_empty();
        if missing_link || (name.is_empty() && (!form.remote || form.index.is_some())) {
            cx.global_mut::<Shell>().subscription_error = Some(
                if missing_link {
                    "请输入订阅链接"
                } else {
                    "请输入配置名称"
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let input = ProfileInput {
            index: form.index,
            name,
            description,
            url: (form.remote && !url.is_empty()).then_some(url),
        };
        submit(generation, Command::ConfigureProfile(input), cx);
    }

    pub(super) fn profile_form(&self, form: &ProfileForm, p: Palette, cx: &Context<Self>) -> Div {
        let shell = cx.global::<Shell>();
        let busy = shell.pending != 0;
        let editable = form.index.is_none() && !busy;
        let field = |title: &'static str, input: &Entity<InputState>| {
            row()
                .gap(px(12.))
                .h(px(46.))
                .flex_shrink_0()
                .child(label(title, 14., p.text).w(px(82.)).flex_shrink_0())
                .child(
                    row()
                        .min_w_0()
                        .flex_1()
                        .child(Input::new(input).disabled(busy).cleanable(!busy)),
                )
        };
        column()
            .px(px(22.))
            .pb(px(17.))
            .min_h_0()
            .flex_1()
            .child(
                row()
                    .h(px(46.))
                    .flex_shrink_0()
                    .child(label("类型", 14., p.text).w(px(94.)))
                    .children([(true, "远程"), (false, "本地")].map(|(remote, title)| {
                        let selected = remote == form.remote;
                        row()
                            .id(("profile-kind", usize::from(remote)))
                            .h(px(32.))
                            .w(px(78.))
                            .gap(px(5.))
                            .justify_center()
                            .border_1()
                            .border_color(p.blue.opacity(0.5))
                            .when(remote, |v| v.rounded_l(px(5.)))
                            .when(!remote, |v| v.rounded_r(px(5.)).border_l_0())
                            .when(selected, |v| v.bg(p.blue))
                            .when(editable, |v| {
                                v.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(Overlay::Profile(form)) = &mut this.overlay {
                                        form.remote = remote;
                                        let input = if remote { &form.url } else { &form.name };
                                        window.focus(&input.focus_handle(cx), cx);
                                        cx.global_mut::<Shell>().subscription_error = None;
                                        cx.notify();
                                    }
                                }))
                            })
                            .when(!editable && !selected, |v| v.opacity(0.42))
                            .child(icon(
                                if remote { "globe" } else { "folder" },
                                16.,
                                if selected { gpui::white() } else { p.blue },
                            ))
                            .child(strong(title, 13., if selected { gpui::white() } else { p.blue }))
                    })),
            )
            .child(field("名称", &form.name))
            .child(field("描述", &form.description))
            .when(form.remote, |body| body.child(field("订阅链接", &form.url)))
            .child(
                column()
                    .id("form-notice")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .when_some(shell.subscription_error.clone(), |body, error| {
                        body.child(label(error, 13., p.danger))
                    }),
            )
            .child(
                row()
                    .gap(px(10.))
                    .justify_end()
                    .flex_shrink_0()
                    .pt(px(8.))
                    .child(
                        outlined("cancel-profile", "取消", p)
                            .when(!busy, |v| {
                                v.on_click(cx.listener(|this, _, _, cx| {
                                    this.overlay = None;
                                    cx.global_mut::<Shell>().subscription_error = None;
                                    cx.notify();
                                }))
                            })
                            .when(busy, |v| v.opacity(0.45)),
                    )
                    .child(
                        solid("save-profile", if busy { "处理中…" } else { "保存" }, p)
                            .when(!busy, |v| {
                                v.on_click(cx.listener(|this, _, _, cx| this.save_profile_info(cx)))
                            })
                            .when(busy, |v| v.opacity(0.5)),
                    ),
            )
    }
}
