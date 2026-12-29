use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};
use clash_verge_app::{
    Activity, Client, Command, DEFAULT_PORT, DnsMode, Mode, Options, ProxyMode, ServiceAction, Session, Snapshot,
    Status,
};
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Global, QuitMode, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use gpui_component::{Root, Theme, ThemeMode};
use tokio::{
    runtime::Builder,
    sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
};

use crate::{
    native::{self, Instance, Shortcut},
    tray::Tray,
    ui::Workspace,
};

pub(super) const TITLE: &str = "Clash Verge GPUI";
pub(super) const MODES: [(Mode, &str); 3] = [(Mode::Rule, "规则"), (Mode::Global, "全局"), (Mode::Direct, "直连")];

pub(super) const fn dns_mode(mode: DnsMode) -> &'static str {
    match mode {
        DnsMode::FakeIp => "Fake IP",
        DnsMode::RedirHost => "Redir Host",
    }
}

struct Arguments {
    options: Options,
    isolated: bool,
    background: bool,
    compact: bool,
    tray: bool,
}

impl Arguments {
    fn parse() -> Result<Self> {
        let mut args = std::env::args_os().skip(1);
        let mut result = Self {
            options: Options::windows()?,
            isolated: cfg!(debug_assertions),
            background: false,
            compact: false,
            tray: true,
        };
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--data-dir") => {
                    result.options.data_dir = args.next().context("Missing data directory")?.into();
                    result.isolated = true;
                }
                Some("--core") => {
                    result.options.binary = args.next().context("Missing core path")?.into();
                    result.isolated = true;
                }
                Some("--isolated") => result.isolated = true,
                Some("--background") => result.background = true,
                Some("--compact") => result.compact = true,
                Some("--no-tray") => result.tray = false,
                _ => bail!("Unknown argument {}", arg.to_string_lossy()),
            }
        }
        Ok(result)
    }
}

#[derive(Clone)]
pub(super) enum Event {
    Show,
    Network,
    ShowGroup(String),
    Menu(String),
    Run(u64, Command),
    Quit,
}

pub(super) struct NetworkPrompt {
    pub(super) title: &'static str,
    pub(super) detail: String,
    generation: u64,
    command: Command,
}

fn confirmation(command: &Command, state: &Snapshot) -> Option<(&'static str, String)> {
    let port = if state.mixed_port == 0 {
        DEFAULT_PORT
    } else {
        state.mixed_port
    };
    let prompt = match command {
        Command::SetLan(Some(lan)) => (
            "允许局域网连接",
            format!(
                "「{}」将通过 {} 提供 HTTP 和 SOCKS5 代理。{} 内的设备无需密码即可使用，请仅在可信网络开启。切换会重启内核，退出程序后关闭共享。",
                lan.name,
                lan.endpoint(port),
                lan.address.trunc()
            ),
        ),
        Command::SetSystemProxy(ProxyMode::Manual) => (
            "开启系统代理",
            format!("当前用户的 Windows 代理将使用 127.0.0.1:{port}。退出程序时恢复原设置。"),
        ),
        Command::SetSystemProxy(ProxyMode::Pac) => (
            "开启 PAC",
            format!("Windows 将使用本地 PAC 脚本，经 127.0.0.1:{port} 代理流量。退出程序时恢复原设置。"),
        ),
        Command::SetTun(true) => {
            let routes = &state.network.routing;
            let strict = if routes.strict {
                "严格路由将添加临时防火墙规则。"
            } else {
                ""
            };
            (
                "开启虚拟网卡",
                format!(
                    "将创建 VergeGPUI 网卡并自动调整路由，排除 {} 个网段。{strict}DNS 请求由内核转发至 {}。",
                    routes.excluded.len(),
                    state.network.dns.addresses()
                ),
            )
        }
        Command::SetTunRouting(routes) if state.network.tun => {
            let strict = if routes.strict {
                "严格路由将添加临时防火墙规则。"
            } else {
                ""
            };
            (
                "应用 TUN 路由",
                format!(
                    "MTU 将设为 {}，排除 {} 个网段。{strict}内核将重启，现有连接会中断。",
                    routes.mtu,
                    routes.excluded.len()
                ),
            )
        }
        Command::SetTunDns(dns) => {
            let name = state.profiles.get(state.active).map_or("", String::as_str);
            let effect = if state.network.tun {
                "将重启内核并应用，现有连接会中断。"
            } else {
                "下次开启 TUN 时生效。"
            };
            (
                "保存当前配置的 DNS",
                format!(
                    "「{name}」将使用 {} 模式，DNS 服务器为 {}。{effect}",
                    dns_mode(dns.mode),
                    dns.addresses()
                ),
            )
        }
        Command::SetTunStack(_) if state.network.tun => (
            "切换 TUN 协议栈",
            "将重启内核并重新创建虚拟网卡，现有连接会中断。".into(),
        ),
        Command::SetServiceMode(true) => (
            "启用服务模式",
            "独立 Windows 服务将以系统权限运行内核。当前连接会中断，退出客户端时内核会停止。".into(),
        ),
        Command::SetServiceMode(false) if state.network.tun && !state.network.elevated => {
            ("关闭服务模式", "将切换为本地内核，同时关闭 TUN。".into())
        }
        Command::ResumeNetwork(true) => (
            "启动时恢复网络设置",
            "下次启动将尝试恢复退出时的系统代理和 TUN。检测到其他代理时会跳过。".into(),
        ),
        Command::ManageService(action) => {
            let (title, detail) = match action {
                ServiceAction::Install => (
                    "安装独立服务",
                    "将请求管理员权限，安装并启动 Clash Verge GPUI Service。服务随 Windows 启动，默认不运行内核。",
                ),
                ServiceAction::Start => ("启动独立服务", "将请求管理员权限，启动 Clash Verge GPUI Service。"),
                ServiceAction::Stop => (
                    "停止独立服务",
                    "将请求管理员权限，停止 Clash Verge GPUI Service。Windows 下次启动时服务会重新运行。",
                ),
                ServiceAction::Repair => (
                    "修复独立服务",
                    "将请求管理员权限，用当前版本替换独立服务和内核文件并重新启动服务。",
                ),
                ServiceAction::Uninstall => (
                    "卸载独立服务",
                    "将请求管理员权限，停止并移除 Clash Verge GPUI Service。保留本地配置和订阅。",
                ),
            };
            (title, detail.to_owned())
        }
        _ => return None,
    };
    Some(prompt)
}

pub(super) struct Shell {
    pub(super) client: Client,
    pub(super) state: Arc<Snapshot>,
    pub(super) message: Option<String>,
    pub(super) subscription_error: Option<String>,
    pub(super) pending: usize,
    pub(super) draft: Option<(Arc<str>, SharedString)>,
    pub(super) confirm_quit: bool,
    pub(super) network_prompt: Option<NetworkPrompt>,
    pub(super) show_network: bool,
    pub(super) data_dir: PathBuf,
    pub(super) focus_group: Option<String>,
    compact: bool,
    window: Option<AnyWindowHandle>,
    opening: bool,
    tray: Option<Tray>,
    shortcut: Option<Shortcut>,
}

impl Global for Shell {}

impl Shell {
    pub(super) const fn has_tray(&self) -> bool {
        self.tray.is_some()
    }

    pub(super) const fn shortcut_active(&self) -> bool {
        self.shortcut.is_some()
    }

    pub(super) fn discard_draft(&mut self) {
        self.draft = None;
        self.confirm_quit = false;
    }

    pub(super) fn can_close_window(cx: &mut App) -> bool {
        let shell = cx.global_mut::<Self>();
        if shell.tray.is_some() || shell.draft.is_none() {
            shell.confirm_quit = false;
            return true;
        }
        shell.confirm_quit = true;
        cx.refresh_windows();
        false
    }
}

pub(super) fn request_quit(cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    if shell.draft.is_none() {
        cx.quit();
        return;
    }
    shell.confirm_quit = true;
    cx.defer(open);
    cx.refresh_windows();
}

pub(super) fn run() -> Result<()> {
    let args = Arguments::parse()?;
    let (events, incoming) = mpsc::unbounded_channel();
    let Some(_instance) = Instance::claim(&args.options.data_dir, events.clone())? else {
        return Ok(());
    };
    let runtime = Builder::new_multi_thread().worker_threads(3).enable_all().build()?;
    let session = if args.isolated {
        Session::start(runtime.handle(), args.options.clone())?
    } else {
        Session::start_windows(runtime.handle())?
    };
    let client = session.client.clone();
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(crate::ui::assets::Assets)
        .run(move |cx| initialize(cx, args, events, incoming, client));
    let result = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(20), session.shutdown()).await });
    runtime.shutdown_timeout(Duration::from_secs(3));
    result.context("Mihomo shutdown timed out")?
}

fn initialize(
    cx: &mut App,
    args: Arguments,
    sender: UnboundedSender<Event>,
    mut events: UnboundedReceiver<Event>,
    client: Client,
) {
    gpui_component::init(cx);
    gpui_component::set_locale("zh-CN");
    Shortcut::listen(sender.clone());
    let mut states = client.subscribe();
    let state = Arc::clone(&states.borrow_and_update());
    let mut message = None;
    let tray = if args.tray {
        Tray::new(sender, &state)
            .map_err(|error| {
                message = Some(format!("托盘不可用，关闭窗口将退出程序。{error}"));
            })
            .ok()
    } else {
        None
    };
    let show = !args.background || tray.is_none();
    cx.set_global(Shell {
        client,
        state: Arc::new(Snapshot::default()),
        message,
        subscription_error: None,
        pending: 0,
        draft: None,
        confirm_quit: false,
        network_prompt: None,
        show_network: false,
        data_dir: std::path::absolute(&args.options.data_dir).unwrap_or(args.options.data_dir),
        focus_group: None,
        compact: args.compact,
        window: None,
        opening: false,
        tray,
        shortcut: None,
    });
    apply_theme(state.dark, state.layout.follow_system, cx);
    receive(state, cx);
    cx.on_window_closed(|cx, id| {
        let shell = cx.global_mut::<Shell>();
        if shell.window.is_some_and(|window| window.window_id() == id) {
            shell.window = None;
            shell.network_prompt = None;
            shell.client.set_activity(Activity::Hidden);
            if shell.tray.is_none() {
                cx.quit();
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while states.changed().await.is_ok() {
            let next = Arc::clone(&states.borrow_and_update());
            cx.update(|cx| receive(next, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(event) = events.recv().await {
            cx.update(|cx| dispatch(event, cx));
        }
    })
    .detach();
    if show {
        open(cx);
    }
}

fn apply_theme(dark: bool, follow_system: bool, cx: &mut App) {
    if follow_system {
        Theme::sync_system_appearance(None, cx);
    } else {
        Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    }
    let theme = Theme::global_mut(cx);
    theme.font_family = "Microsoft YaHei UI".into();
    theme.mono_font_family = "Consolas".into();
}

fn receive(state: Arc<Snapshot>, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    let previous = &shell.state;
    let theme_changed = previous.dark != state.dark || previous.layout.follow_system != state.layout.follow_system;
    if previous.generation != state.generation {
        shell.network_prompt = None;
    }
    let view_changed = match (&previous.view, &state.view) {
        (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
        (None, None) => false,
        _ => true,
    };
    if (view_changed
        || previous.mode != state.mode
        || previous.generation != state.generation
        || previous.network != state.network
        || previous.status != state.status)
        && let Some(tray) = &mut shell.tray
        && let Err(error) = tray.update(&state)
    {
        shell.message = Some(format!("托盘更新失败。{error}"));
    }
    if state.shortcut != previous.shortcut {
        if state.shortcut {
            match Shortcut::register() {
                Ok(shortcut) => shell.shortcut = Some(shortcut),
                Err(error) => shell.message = Some(format!("无法注册 Ctrl + Alt + V。{error}")),
            }
        } else {
            shell.shortcut = None;
        }
    }
    let visible = shell.window.is_some();
    if state.status != Status::Starting
        && shell.draft.as_ref().is_some_and(|(source, draft)| {
            !Arc::ptr_eq(source, &state.source) && draft.as_ref() == state.source.as_ref()
        })
    {
        shell.discard_draft();
    }
    shell.state = state;
    if theme_changed {
        apply_theme(shell.state.dark, shell.state.layout.follow_system, cx);
    }
    if visible {
        cx.refresh_windows();
    }
}

fn dispatch(event: Event, cx: &mut App) {
    match event {
        Event::Show => open(cx),
        Event::Network => {
            cx.global_mut::<Shell>().show_network = true;
            open(cx);
            cx.refresh_windows();
        }
        Event::ShowGroup(group) => {
            cx.global_mut::<Shell>().focus_group = Some(group);
            open(cx);
            cx.refresh_windows();
        }
        Event::Quit => request_quit(cx),
        Event::Run(generation, command) => {
            submit(generation, command, cx);
            if cx.global::<Shell>().network_prompt.is_some() {
                open(cx);
            }
        }
        Event::Menu(id) => {
            if let Some(action) = cx.global::<Shell>().tray.as_ref().and_then(|tray| tray.action(&id)) {
                dispatch(action, cx);
            }
        }
    }
}

pub(super) fn submit(generation: u64, command: Command, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    shell.network_prompt = None;
    if let Some((title, detail)) = confirmation(&command, &shell.state) {
        shell.network_prompt = Some(NetworkPrompt {
            title,
            detail,
            generation,
            command,
        });
        cx.refresh_windows();
        return;
    }
    issue(generation, command, cx);
}

pub(super) fn approve_network(cx: &mut App) {
    if let Some(request) = cx.global_mut::<Shell>().network_prompt.take() {
        issue(request.generation, request.command, cx);
    }
}

fn issue(generation: u64, command: Command, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    let subscribing = matches!(command, Command::Subscribe(_) | Command::ConfigureProfile(_));
    if subscribing {
        shell.subscription_error = None;
    }
    shell.message = None;
    match shell.client.request(generation, command) {
        Ok(reply) => {
            shell.pending += 1;
            cx.spawn(async move |cx| {
                let result = reply.await.context("Command interrupted").and_then(|result| result);
                cx.update(|cx| {
                    let shell = cx.global_mut::<Shell>();
                    shell.pending = shell.pending.saturating_sub(1);
                    if let Err(error) = result {
                        let message = Some(format!("{error:#}"));
                        if subscribing {
                            shell.subscription_error = message;
                        } else {
                            shell.message = message;
                        }
                    }
                    cx.refresh_windows();
                });
            })
            .detach();
        }
        Err(error) if subscribing => shell.subscription_error = Some(error.to_string()),
        Err(error) => shell.message = Some(error.to_string()),
    }
    cx.refresh_windows();
}

fn open(cx: &mut App) {
    if let Some(handle) = cx.global::<Shell>().window
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        cx.activate(true);
        return;
    }
    let shell = cx.global_mut::<Shell>();
    if shell.opening {
        return;
    }
    shell.opening = true;
    let minimum = size(px(520.), px(520.));
    let initial = if shell.compact {
        minimum
    } else {
        size(px(940.), px(700.))
    };
    let bounds = Bounds::centered(None, initial, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(minimum),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            ..Default::default()
        }),
        app_id: Some("ClashVerge.GPUI".to_owned()),
        ..WindowOptions::default()
    };
    let task = cx.open_window(options, |window, cx| {
        if cx.global::<Shell>().state.layout.follow_system {
            apply_theme(false, true, cx);
        }
        window
            .observe_window_appearance(|_, cx| {
                if cx.global::<Shell>().state.layout.follow_system {
                    apply_theme(false, true, cx);
                }
            })
            .detach();
        let view = cx.new(|cx| Workspace::new(window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let shell = cx.global_mut::<Shell>();
            shell.opening = false;
            match result {
                Ok(handle) => {
                    shell.window = Some(handle.into());
                    cx.activate(true);
                }
                Err(error) => {
                    native::alert(&format!("无法创建主窗口。{error:#}"));
                    cx.quit();
                }
            }
        });
    })
    .detach();
}

pub(super) const fn status_text(status: Status) -> &'static str {
    match status {
        Status::Starting => "正在启动",
        Status::Running => "运行中",
        Status::Stopped => "已停止",
        Status::Failed => "启动失败",
    }
}
