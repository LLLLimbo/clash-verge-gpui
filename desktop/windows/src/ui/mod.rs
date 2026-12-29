pub(crate) mod assets;
mod chains;
mod connections;
mod diagnostics;
mod dialogs;
mod group_icons;
mod home;
mod lists;
mod navigation;
mod network;
mod picker;
mod profile_form;
mod profiles;
mod proxies;
mod settings;
mod style;
mod traffic;

use std::sync::Arc;

use clash_verge_app::{Activity, DEFAULT_PORT, Mode, Snapshot, Status};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{EditorState, Input, InputEvent, InputState};

use crate::shell::Shell;
use style::{Palette, action, button, column, icon, label, row, strong};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Proxies,
    Profiles,
    Connections,
    Rules,
    Logs,
    Tests,
    Settings,
    Network,
}

enum Overlay {
    HomeCards([bool; 9]),
    Picker(picker::Picker),
    Providers,
    RuleSets,
    Connection(Arc<clash_verge_app::Connection>),
    Columns(clash_verge_app::Layout),
    Profile(profile_form::ProfileForm),
    Notice,
    Port,
    Runtime(Option<Entity<EditorState>>),
}

struct EditorBuffer {
    source: Arc<str>,
    editor: Entity<EditorState>,
    _subscription: gpui::Subscription,
}

pub(super) struct Workspace {
    page: Page,
    reordering: bool,
    wide: bool,
    short: bool,
    chart: traffic::Chart,
    overlay: Option<Overlay>,
    modal_focus: gpui::FocusHandle,
    targets: picker::Targets,
    show_tun: bool,
    editing_profile: bool,
    pause_logs: bool,
    oldest_logs: bool,
    connection_network: usize,
    ascending: bool,
    connection_order: usize,
    log_filter: usize,
    proxy_scroll: gpui::ScrollHandle,
    node_scroll: gpui::UniformListScrollHandle,
    group_icons: group_icons::Icons,
    profile_generation: u64,
    search: Entity<InputState>,
    test_url: Entity<InputState>,
    show_test: bool,
    chain: Option<chains::ChainDraft>,
    port: Entity<InputState>,
    bypass: Entity<InputState>,
    network_back: Page,
    network_scroll: gpui::ScrollHandle,
    choosing_lan: bool,
    routing_editor: Option<network::RoutingEditor>,
    dns_editor: Option<network::DnsEditor>,
    subscription_link: Entity<InputState>,
    subscription_for: Option<usize>,
    editor: Option<EditorBuffer>,
    group: String,
    mode: Mode,
    showing_closed: bool,
    batch_profiles: Option<std::collections::BTreeSet<usize>>,
    confirm_delete: Option<Vec<usize>>,
    dismissed: Option<String>,
}

impl Workspace {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.global::<Shell>().client.set_activity(Activity::Dashboard);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索"));
        let test_url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("测试地址")
                .default_value("https://cp.cloudflare.com/generate_204")
        });
        let port = cx.new(|cx| InputState::new(window, cx).placeholder(DEFAULT_PORT.to_string()));
        let bypass = cx.new(|cx| InputState::new(window, cx).placeholder("*.example.com;intranet.local"));
        let subscription_link = cx.new(|cx| InputState::new(window, cx).placeholder("订阅文件链接").masked(true));
        cx.subscribe(&subscription_link, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                cx.global_mut::<Shell>().subscription_error = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.download_subscription(cx),
            _ => {}
        })
        .detach();
        cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        cx.subscribe(&bypass, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        window.on_window_should_close(cx, |_, cx| Shell::can_close_window(cx));
        Self {
            page: Page::Home,
            reordering: false,
            wide: true,
            short: false,
            chart: traffic::Chart::default(),
            overlay: None,
            modal_focus: cx.focus_handle(),
            targets: picker::Targets::default(),
            show_tun: false,
            editing_profile: false,
            pause_logs: false,
            oldest_logs: false,
            log_filter: 0,
            connection_network: 0,
            ascending: false,
            connection_order: 0,
            proxy_scroll: gpui::ScrollHandle::new(),
            node_scroll: gpui::UniformListScrollHandle::new(),
            group_icons: group_icons::Icons::default(),
            profile_generation: 0,
            search,
            test_url,
            show_test: false,
            chain: None,
            port,
            bypass,
            network_back: Page::Settings,
            network_scroll: gpui::ScrollHandle::new(),
            choosing_lan: false,
            routing_editor: None,
            dns_editor: None,
            subscription_link,
            subscription_for: None,
            editor: None,
            group: String::new(),
            mode: cx.global::<Shell>().state.mode,
            showing_closed: false,
            confirm_delete: None,
            batch_profiles: None,
            dismissed: None,
        }
    }

    fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page == self.page {
            return;
        }
        if page == Page::Network {
            self.network_back = self.page;
            self.network_scroll = gpui::ScrollHandle::new();
        }
        self.page = page;
        self.chart.clear_hover();
        self.overlay = None;
        self.close_subscription(window, cx);
        self.editing_profile = page == Page::Profiles && cx.global::<Shell>().draft.is_some();
        self.choosing_lan = false;
        self.routing_editor = None;
        self.dns_editor = None;
        self.confirm_delete = None;
        self.batch_profiles = None;
        self.search.update(cx, |state, cx| state.set_value("", window, cx));
        let shell = cx.global_mut::<Shell>();
        shell.network_prompt = None;
        shell.client.set_activity(if self.pause_logs && page == Page::Logs {
            Activity::Sidebar
        } else {
            page.activity()
        });
        if page == Page::Network {
            let value = shell.state.network.bypass.clone();
            self.bypass.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    fn search_box(&self, p: Palette) -> Div {
        row().min_w_0().flex_1().max_w(px(290.)).child(
            Input::new(&self.search)
                .cleanable(true)
                .prefix(icon("search", 15., p.muted)),
        )
    }

    fn header(&self, state: &Snapshot, width: f32, p: Palette, cx: &Context<Self>) -> Div {
        let help = || {
            action("help", "help", "使用手册", p).on_click(|_, _, cx| {
                cx.open_url(concat!(
                    env!("CARGO_PKG_REPOSITORY"),
                    "/blob/gpui-windows/desktop/README.md"
                ))
            })
        };
        let tools = match self.page {
            Page::Home => row()
                .child(
                    action("lightweight", "history-edu", "轻量模式", p).on_click(|_, window, cx| {
                        if cx.global::<Shell>().has_tray() {
                            window.remove_window();
                        } else {
                            window.minimize_window();
                        }
                    }),
                )
                .child(help())
                .child(
                    action("home-cards", "settings", "首页设置", p).on_click(cx.listener(|this, _, window, cx| {
                        this.open_overlay(Overlay::HomeCards(cx.global::<Shell>().state.layout.home), window, cx)
                    })),
                ),
            Page::Proxies => self.proxy_tools(state, width, p, cx),
            Page::Network => row().child(
                action("network-back", "chevron-left", "返回", p)
                    .on_click(cx.listener(|this, _, window, cx| this.navigate(this.network_back, window, cx))),
            ),
            Page::Settings => row()
                .w(px(if width > 600. { 306. } else { 231. }))
                .gap(px(4.))
                .child(self.search_box(p).max_w(px(if width > 600. { 190. } else { 115. })))
                .child(help())
                .child(
                    action("releases", "download", "下载最新版本", p)
                        .on_click(|_, _, cx| cx.open_url(concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest"))),
                )
                .child(
                    action("github", "github", "GitHub", p)
                        .on_click(|_, _, cx| cx.open_url(env!("CARGO_PKG_REPOSITORY"))),
                ),
            Page::Tests => self.test_tools(state, p, cx),
            Page::Profiles => self.profile_tools(state, p, cx),
            Page::Logs | Page::Rules | Page::Connections => self.list_tools(state, p, cx),
        };
        let title = if self.page == Page::Profiles && self.editing_profile {
            "编辑配置"
        } else {
            self.page.title()
        };
        row()
            .w_full()
            .h(px(63.))
            .flex_shrink_0()
            .pt(px(5.))
            .px(px(if width < 465. { 12. } else { 20. }))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .justify_between()
            .child(
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(strong(title, 20., p.text).font_weight(FontWeight::BOLD))
                    .when(cx.global::<Shell>().pending > 0, |line| line.child(style::dot(p.blue))),
            )
            .child(tools)
    }

    fn quit_prompt(&self, p: Palette, cx: &Context<Self>) -> Div {
        row()
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
            .bg(p.blush)
            .rounded(px(9.))
            .flex_shrink_0()
            .child(strong("配置尚未保存", 13., p.danger).flex_1())
            .child(
                button("edit", "pencil", "继续编辑", p).on_click(cx.listener(|this, _, window, cx| {
                    cx.global_mut::<Shell>().confirm_quit = false;
                    this.navigate(Page::Profiles, window, cx);
                    this.editing_profile = true;
                    cx.notify();
                })),
            )
            .child(button("discard-exit", "log-out", "放弃并退出", p).on_click(|_, _, cx| {
                cx.global_mut::<Shell>().discard_draft();
                cx.quit();
            }))
    }

    fn banner(&mut self, state: &Snapshot, p: Palette, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let text = cx
            .global::<Shell>()
            .message
            .clone()
            .or_else(|| state.error.clone())
            .or_else(|| state.network.notice.clone())
            .or_else(|| {
                state
                    .stream_error
                    .as_ref()
                    .map(|error| format!("正在重新连接  {error}"))
            });
        if text.is_none() {
            self.dismissed = None;
        }
        let text = text.filter(|value| Some(value) != self.dismissed.as_ref())?;
        Some(
            row()
                .w_full()
                .p(px(10.))
                .gap(px(8.))
                .rounded(px(9.))
                .bg(p.blush)
                .flex_shrink_0()
                .child(icon("circle-alert", 16., p.danger))
                .child(label(text.clone(), 12., p.danger).min_w_0().flex_1().truncate())
                .child(
                    row()
                        .id("dismiss")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dismissed = Some(text.clone());
                            cx.notify();
                        }))
                        .child(icon("x", 15., p.danger)),
                ),
        )
    }

    fn body(
        &mut self,
        state: &Snapshot,
        width: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.page {
            Page::Home => self.home(state, width, p, cx).into_any_element(),
            Page::Network => self.network(state, width, p, cx).into_any_element(),
            Page::Proxies => self
                .proxies(state, f32::from(window.viewport_size().width), p, cx)
                .into_any_element(),
            Page::Profiles => self.profiles(state, width, p, window, cx).into_any_element(),
            Page::Rules => self.rules(state, p, cx).into_any_element(),
            Page::Connections => self.connections(state, width, p, cx).into_any_element(),
            Page::Tests => self.tests(state, width, p).into_any_element(),
            Page::Logs => self.logs(state, p, cx).into_any_element(),
            Page::Settings => self.settings(state, width, p, cx).into_any_element(),
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = Arc::clone(&cx.global::<Shell>().state);
        if self
            .routing_editor
            .as_ref()
            .is_some_and(|draft| draft.original != state.network.routing)
        {
            self.routing_editor = None;
        }
        if self
            .dns_editor
            .as_ref()
            .is_some_and(|draft| draft.active != state.active || draft.original != state.network.dns)
        {
            self.dns_editor = None;
        }
        if std::mem::take(&mut cx.global_mut::<Shell>().show_network) {
            self.navigate(Page::Network, window, cx);
        }
        if self.profile_generation != state.generation {
            self.node_scroll = gpui::UniformListScrollHandle::new();
            self.group_icons = group_icons::Icons::default();
            self.profile_generation = state.generation;
            self.overlay = None;
            self.chain = None;
            self.confirm_delete = None;
            self.batch_profiles = None;
        }
        if state.status == Status::Running && self.mode != state.mode {
            self.chain = None;
            if matches!(self.overlay, Some(Overlay::Picker(_))) {
                self.overlay = None;
            }
            self.mode = state.mode;
            self.group.clear();
        }
        if let Some(group) = cx.global_mut::<Shell>().focus_group.take() {
            if self.page != Page::Proxies {
                self.navigate(Page::Proxies, window, cx);
            }
            let index = state.view.as_deref().and_then(|view| {
                proxies::proxy_groups(view, state.mode)
                    .iter()
                    .position(|g| g.name == group.as_str())
            });
            self.focus_proxy_group(group, index, window, cx);
        }
        if self.page == Page::Proxies
            && !self.group.is_empty()
            && let Some(view) = state.view.as_deref()
            && (clash_verge_app::group(view, &self.group).is_none()
                || (state.mode == Mode::Global
                    && !proxies::proxy_groups(view, state.mode)
                        .iter()
                        .any(|g| g.name == self.group.as_str())))
        {
            self.focus_proxy_group(String::new(), None, window, cx);
        }
        let p = style::palette(cx);
        if !state.layout.group_icons {
            self.group_icons = group_icons::Icons::default();
        } else if self.page == Page::Proxies && state.status == Status::Running {
            self.load_group_icons(cx);
        }
        if self.page == Page::Home {
            self.targets.refresh(&state.rules);
        }
        let width = f32::from(window.viewport_size().width);
        let compact = state.layout.collapsed || width < 650.;
        let available = width - if compact { 72. } else { 200. };
        self.wide = width >= 900.;
        self.short = f32::from(window.viewport_size().height) < 685.;
        let padding = match self.page {
            Page::Proxies | Page::Logs | Page::Connections | Page::Rules => 0.,
            Page::Home | Page::Tests | Page::Settings => 12.,
            _ => 10.,
        };
        let banner = self.banner(&state, p, cx);
        let body = self.body(&state, available - 2. * padding, p, window, cx);
        let content = column()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(self.header(&state, available, p, cx))
            .when(cx.global::<Shell>().confirm_quit, |body| {
                body.child(self.quit_prompt(p, cx))
            })
            .children(network::approval(p, cx))
            .children(banner)
            .child(column().min_h_0().min_w_0().flex_1().p(px(padding)).child(body));
        row()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(14.))
            .font_family("Microsoft YaHei UI")
            .child(self.sidebar(&state, compact, p, cx))
            .child(content)
            .children(self.dialog(&state, window, p, cx))
            .when(self.overlay.is_some(), |root| {
                root.capture_key_down(cx.listener(Self::dialog_key))
            })
    }
}
