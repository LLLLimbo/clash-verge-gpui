use std::{
    fs::{File, OpenOptions},
    net::{Ipv4Addr, TcpListener, UdpSocket},
    num::NonZeroUsize,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use clash_verge_task::retry::{RetryError, RetryPolicy, retry_with_state};
use futures::future::{BoxFuture, Fuse, FusedFuture as _, FutureExt as _};
use futures::{StreamExt as _, TryStreamExt as _, stream};
use hyper::Method;
use serde::Deserialize;
use serde_json::json;
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{MissedTickBehavior, interval, timeout},
};

use crate::{
    Activity, ChainAction, Command, LanInterface, Mode, ProfileInput, ProxyMode, Rule, ServiceAction, Snapshot, Status,
    core::Core,
    delay::{Probe, Scope},
    feed::Feeds,
    model::NetworkSettings,
    network::{Network, proxy, tun},
    profile::{Config, Profile, Store},
    proxies, service,
};

#[derive(Clone)]
pub struct Options {
    pub binary: PathBuf,
    pub data_dir: PathBuf,
}

impl Options {
    pub fn windows() -> Result<Self> {
        Ok(Self {
            binary: std::env::current_exe()?.with_file_name(service::BINARY),
            data_dir: crate::default_data_dir()?,
        })
    }
}

struct Request {
    generation: u64,
    command: Command,
    reply: oneshot::Sender<Result<()>>,
}

enum Downloaded {
    New(Box<Profile>),
    Updates(Vec<(usize, Profile)>),
}

struct Download {
    generation: u64,
    importing: bool,
    result: Result<Downloaded>,
    reply: oneshot::Sender<Result<()>>,
}

type PendingDownload = Fuse<BoxFuture<'static, Download>>;
type PendingService = Fuse<BoxFuture<'static, (oneshot::Sender<Result<()>>, Result<()>)>>;

impl Download {
    async fn fetch(generation: u64, command: Command, store: Store, reply: oneshot::Sender<Result<()>>) -> Self {
        let importing = matches!(command, Command::Subscribe(_) | Command::ConfigureProfile(_));
        let result = match command {
            Command::Subscribe(url) => Profile::fetch(url).await.map(Box::new).map(Downloaded::New),
            Command::ConfigureProfile(input) => Self::configured(&store, input).await,
            Command::UpdateSubscription => Self::refresh(&store, vec![store.active]).await,
            Command::UpdateSubscriptions(indexes) => Self::refresh(&store, indexes).await,
            _ => unreachable!(),
        };
        Self {
            generation,
            importing,
            result,
            reply,
        }
    }

    async fn configured(store: &Store, input: ProfileInput) -> Result<Downloaded> {
        if let Some(index) = input.index {
            ensure!(
                store
                    .profiles
                    .get(index)
                    .is_some_and(|item| item.subscription.is_some()),
                "订阅已变更"
            );
        }
        let mut profile = Profile::fetch(input.url.context("请输入订阅链接")?).await?;
        if let Some(i) = input.index {
            profile.retain_info(&store.profiles[i]);
        }
        if !input.name.trim().is_empty() {
            profile.edit(&input.name, &input.description)?;
        } else {
            let name = profile.name.clone();
            profile.edit(&name, &input.description)?;
        }
        Ok(match input.index {
            Some(i) => Downloaded::Updates(vec![(i, profile)]),
            None => Downloaded::New(Box::new(profile)),
        })
    }

    async fn refresh(store: &Store, mut indexes: Vec<usize>) -> Result<Downloaded> {
        indexes.sort_unstable();
        indexes.dedup();
        ensure!(!indexes.is_empty(), "暂无可更新的订阅");
        let profiles = stream::iter(indexes)
            .map(|i| async move {
                let item = store.profiles.get(i).context("订阅已移除")?;
                let url = item.subscription.as_ref().context("当前配置没有订阅地址")?;
                let mut next = Profile::fetch(url.text.to_string())
                    .await
                    .with_context(|| format!("更新“{}”失败", item.name))?;
                next.retain_info(item);
                Ok::<_, anyhow::Error>((i, next))
            })
            .buffer_unordered(4)
            .try_collect()
            .await?;
        Ok(Downloaded::Updates(profiles))
    }
}

#[derive(Clone)]
pub struct Client {
    runtime: Handle,
    commands: mpsc::Sender<Request>,
    activity: watch::Sender<Activity>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
}

impl Client {
    pub fn group_icons(&self, generation: u64) -> mpsc::Receiver<(String, Vec<u8>)> {
        let state = self.current();
        if state.generation == generation {
            crate::icons::load(&self.runtime, &state)
        } else {
            mpsc::channel(1).1
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshots.clone()
    }

    pub fn current(&self) -> Arc<Snapshot> {
        Arc::clone(&self.snapshots.borrow())
    }

    pub fn set_activity(&self, activity: Activity) {
        self.activity.send_if_modified(|current| {
            let changed = *current != activity;
            *current = activity;
            changed
        });
    }

    pub fn request(&self, generation: u64, command: Command) -> Result<oneshot::Receiver<Result<()>>> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .try_send(Request {
                generation,
                command,
                reply,
            })
            .map_err(|error| anyhow::anyhow!("Cannot queue command. {error}"))?;
        Ok(answer)
    }
}

pub struct Session {
    pub client: Client,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<Result<()>>,
}

impl Session {
    pub fn start(runtime: &Handle, options: Options) -> Result<Self> {
        Self::open(runtime, options, Network::default())
    }

    pub fn start_windows(runtime: &Handle) -> Result<Self> {
        let options = Options::windows()?;
        ensure!(!cfg!(debug_assertions), "调试构建仅允许隔离模式");
        crate::assets::verify_core(&options.binary)?;
        let network = Network::windows(options.data_dir.clone());
        Self::open(runtime, options, network)
    }

    pub(crate) fn open(runtime: &Handle, mut options: Options, network: Network) -> Result<Self> {
        std::fs::create_dir_all(&options.data_dir)?;
        options.data_dir = options.data_dir.canonicalize()?;
        options.binary = std::path::absolute(&options.binary)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(options.data_dir.join("instance.lock"))?;
        lock.try_lock().context("Profile directory is in use")?;
        let store = Store::load(&options.data_dir)?;
        let data_dir = options.data_dir.clone();
        let options = crate::assets::prepare(options, network.platform().is_ok())?;
        let (updates, snapshots) = watch::channel(Arc::new(Snapshot::default()));
        let (commands, requests) = mpsc::channel(32);
        let (activity, activity_rx) = watch::channel(Activity::Hidden);
        let (shutdown, finish) = oneshot::channel();
        let worker = Worker {
            _lock: lock,
            data_dir,
            network,
            options,
            store,
            core: None,
            state: Snapshot::default(),
            updates,
            activity: activity_rx,
            feeds: Feeds::new(None, Activity::Hidden),
            probe: Probe::default(),
            checks: crate::diagnostics::Checks::default(),
        };
        let task = runtime.spawn(worker.run(requests, finish));
        Ok(Self {
            client: Client {
                runtime: runtime.clone(),
                commands,
                activity,
                snapshots,
            },
            shutdown,
            task,
        })
    }

    pub async fn shutdown(self) -> Result<()> {
        let _ = self.shutdown.send(());
        self.task.await?
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Settings {
    mode: Mode,
    tun: tun::Tun,
    mixed_port: u16,
    allow_lan: bool,
    bind_address: String,
    lan_allowed_ips: Option<Vec<ipnet::IpNet>>,
}

impl Settings {
    fn confirm_port(&self, expected: u16, lan: Option<&LanInterface>) -> Result<()> {
        ensure!(self.mixed_port == expected, "内核混合端口与设置不一致");
        ensure!(
            self.allow_lan == lan.is_some() && self.bind_address == "127.0.0.1",
            "内核监听地址与设置不一致"
        );
        if let Some(lan) = lan {
            let allowed = lan.allowed().map(ipnet::IpNet::V4);
            ensure!(
                self.lan_allowed_ips.as_deref() == Some(&allowed),
                "局域网允许范围与设置不一致"
            );
        }
        Ok(())
    }

    fn confirm_start(&self, config: &Config) -> Result<()> {
        if let Some(expected) = config.runtime.get("mode").and_then(serde_yaml_ng::Value::as_str) {
            let mode = serde_json::to_value(self.mode)?;
            ensure!(
                mode.as_str().is_some_and(|value| value.eq_ignore_ascii_case(expected)),
                "内核尚未应用配置的运行模式"
            );
        }
        self.tun.staged(config.tun.as_ref())
    }
}

fn check_port(port: u16) -> Result<()> {
    if port != 0 {
        let address = (Ipv4Addr::LOCALHOST, port);
        let _tcp = TcpListener::bind(address).with_context(|| format!("本机 TCP 端口 {port} 不可用"))?;
        let _udp = UdpSocket::bind(address).with_context(|| format!("本机 UDP 端口 {port} 不可用"))?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Rules {
    rules: Vec<Rule>,
}

struct Worker {
    _lock: File,
    data_dir: PathBuf,
    options: Options,
    store: Store,
    network: Network,
    core: Option<Core>,
    state: Snapshot,
    updates: watch::Sender<Arc<Snapshot>>,
    activity: watch::Receiver<Activity>,
    feeds: Feeds,
    probe: Probe,
    checks: crate::diagnostics::Checks,
}

impl Worker {
    fn publish(&self) {
        let mut snapshot = self.state.clone();
        snapshot.network = self.network.snapshot(&self.store.network);
        snapshot.network.dns = self.store.current().dns.clone();
        self.updates.send_replace(Arc::new(snapshot));
    }

    fn describe_profiles(&mut self) {
        self.state.profiles = Arc::new(self.store.profiles.iter().map(|item| item.name.clone()).collect());
        self.state.profile_info = Arc::new(self.store.profiles.iter().map(Profile::summary).collect());
        self.state.active = self.store.active;
        self.state.source = Arc::clone(&self.store.current().source.text);
        self.state.chains = Arc::new(self.store.current().chains.clone());
        self.state.subscribed = self.store.current().subscription.is_some();
        self.state.usage = self.store.current().usage;
        self.state.mixed_port = self.store.port;
        self.state.dark = self.store.dark;
        self.state.layout = self.store.layout;
        self.state.home_group.clone_from(&self.store.current().home_group);
        self.state.shortcut = self.store.shortcut;
        self.state.follow_parent = self.store.follow_parent;
        self.state.close_previous = self.store.close_previous;
    }

    fn subscribe(&mut self) {
        let activity = *self.activity.borrow_and_update();
        self.feeds = Feeds::new(self.core.as_ref().map(|item| &item.pipe), activity);
        self.state.stream_error = None;
        if activity != Activity::Connections {
            self.state.connections = Arc::default();
        }
        if activity == Activity::Hidden {
            self.state.traffic = Arc::default();
        }
    }

    async fn apply_group_poll(&mut self, previous: Option<Arc<clash_verge_proxy_view::ProxyViewV1>>) -> bool {
        let Some(previous) = previous else { return false };
        self.state
            .view
            .as_ref()
            .is_some_and(|view| Arc::ptr_eq(view, &previous))
            && self.read_proxies().await.is_ok()
    }

    async fn initialize(&mut self) {
        self.network.initialize(&mut self.store.network);
        if let Err(error) = self.start_or_fallback().await {
            self.state.error = Some(format!("{error:#}"));
        }
        self.publish();
    }

    fn poll_groups(&self) -> Fuse<BoxFuture<'static, Option<Arc<clash_verge_proxy_view::ProxyViewV1>>>> {
        if let (Some(core), Some(view)) = (&self.core, &self.state.view)
            && view.groups.iter().any(proxies::automatic)
        {
            return proxies::check_automatic(core.pipe.clone(), Arc::clone(view))
                .boxed()
                .fuse();
        }
        Fuse::terminated()
    }

    async fn run(mut self, mut requests: mpsc::Receiver<Request>, mut finish: oneshot::Receiver<()>) -> Result<()> {
        let mut health = interval(Duration::from_secs(1));
        health.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_recovery = None;
        let mut download = PendingDownload::terminated();
        let mut management = PendingService::terminated();
        let mut inspection = interval(Duration::from_secs(5));
        inspection.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut group_poll = interval(Duration::from_secs(3));
        group_poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut group_check = Fuse::terminated();
        self.initialize().await;
        loop {
            let changed = tokio::select! {
                _ = &mut finish => break,
                result = self.activity.changed() => {
                    if result.is_err() { break; }
                    self.subscribe();
                    true
                }
                request = requests.recv() => {
                    let Some(request) = request else { break };
                    self.dispatch(request, &mut download, &mut management).await;
                    continue;
                }
                (reply, result) = &mut management => {
                    self.network.inspect();
                    self.reply(reply, result);
                    continue;
                }
                _ = inspection.tick() => self.poll_network().await,
                result = &mut download => {
                    self.finish_download(result).await;
                    continue;
                }
                _ = group_poll.tick(), if group_check.is_terminated() => {
                    group_check = self.poll_groups();
                    continue;
                }
                changed = &mut group_check => self.apply_group_poll(changed).await,
                () = self.feeds.collect(&mut self.state) => true,
                batch = self.probe.next() => {
                    self.probe.apply(&mut self.state.delay, batch);
                    true
                }
                outcome = self.checks.next() => {
                    self.checks.apply(outcome, &mut self.state.diagnostics);
                    true
                }
                _ = health.tick() => self.check_health(&mut last_recovery).await,
            };
            if changed {
                self.publish();
            }
        }
        self.stop(Status::Stopped).await
    }

    async fn dispatch(&mut self, request: Request, download: &mut PendingDownload, management: &mut PendingService) {
        let Request {
            generation,
            command,
            reply,
        } = request;
        if generation != self.state.generation {
            let _ = reply.send(Err(anyhow::anyhow!("The core session has changed")));
            return;
        }
        if !management.is_terminated() && matches!(command, Command::ManageService(_) | Command::SetServiceMode(_)) {
            let _ = reply.send(Err(anyhow::anyhow!("服务操作尚未结束")));
            return;
        }
        if let Command::ManageService(action) = command {
            let platform = match self.allow_maintenance(action) {
                Ok(platform) => platform,
                Err(error) => {
                    self.reply(reply, Err(error));
                    return;
                }
            };
            *management = async move {
                let result = tokio::task::spawn_blocking(move || platform.manage(action)).await;
                (reply, result.map_err(anyhow::Error::from).and_then(|result| result))
            }
            .boxed()
            .fuse();
            return;
        }
        if matches!(
            command,
            Command::Subscribe(_)
                | Command::ConfigureProfile(ProfileInput { url: Some(_), .. })
                | Command::UpdateSubscription
                | Command::UpdateSubscriptions(_)
        ) {
            if !download.is_terminated() {
                let _ = reply.send(Err(anyhow::anyhow!("已有订阅正在下载")));
                return;
            }
            *download = Download::fetch(generation, command, self.store.clone(), reply)
                .boxed()
                .fuse();
            return;
        }
        let result = self.execute(command).await;
        self.reply(reply, result);
    }

    async fn finish_download(&mut self, download: Download) {
        if download.generation != self.state.generation {
            let _ = download.reply.send(Err(anyhow::anyhow!("配置已更改，下载结果未应用")));
            return;
        }
        let result = match download.result {
            Ok(Downloaded::New(profile)) => self.install_profile(*profile).await,
            Ok(Downloaded::Updates(updates)) => self.update_profiles(updates).await,
            Err(error) => Err(error),
        };
        if download.importing && result.is_err() && self.state.status != Status::Failed {
            self.publish();
            let _ = download.reply.send(result);
        } else {
            self.reply(download.reply, result);
        }
    }

    async fn check_health(&mut self, last_recovery: &mut Option<Instant>) -> bool {
        self.recover(last_recovery).await || self.monitor_network().await
    }

    async fn recover(&mut self, last: &mut Option<Instant>) -> bool {
        let Some(core) = self.core.as_mut() else { return false };
        let Err(error) = core.check() else { return false };
        self.core = None;
        if self.store.network.service || self.store.network.active() {
            self.store.network.service = false;
            self.store.network.disconnect();
            self.network.state.notice = Some("内核连接中断，已停用服务模式和网络共享，释放系统代理和 TUN".into());
        }
        let recent = last.is_some_and(|time| time.elapsed() < Duration::from_secs(30));
        let result = if recent {
            self.stop(Status::Failed).await
        } else {
            *last = Some(Instant::now());
            self.restart().await
        };
        self.state.error = Some(match result {
            Ok(()) if !recent => "内核意外退出，已自动恢复。".to_owned(),
            Ok(()) => format!("内核连续异常退出，已停止重试。{error:#}"),
            Err(restart) => format!("内核恢复失败。{restart:#}"),
        });
        true
    }

    fn allow_maintenance(&self, action: ServiceAction) -> Result<Arc<dyn crate::network::Platform>> {
        if matches!(
            action,
            ServiceAction::Stop | ServiceAction::Uninstall | ServiceAction::Repair
        ) {
            ensure!(!self.network.state.service_mode, "请先关闭服务模式");
        }
        self.network.platform().map(Arc::clone)
    }

    async fn poll_network(&mut self) -> bool {
        let previous = self.network.state.clone();
        if let Err(error) = self.inspect_network().await {
            self.state.error = Some(format!("{error:#}"));
            return true;
        }
        previous != self.network.state
    }

    async fn inspect_network(&mut self) -> Result<()> {
        self.network.inspect();
        if let Some(lan) = &self.network.state.lan
            && !self.network.state.interfaces.contains(lan)
        {
            self.store.network.lan = None;
            let result = self.start_or_fallback().await;
            self.network.state.notice = Some("网卡或地址已变更，已关闭局域网连接".into());
            result?;
        }
        Ok(())
    }

    async fn monitor_network(&mut self) -> bool {
        if self.network.mode() != ProxyMode::Off && (self.core.is_none() || self.store.network.proxy == ProxyMode::Off)
        {
            let result = self.network.release_proxy();
            self.state.error = result
                .err()
                .map(|error| format!("恢复 Windows 代理设置失败。{error:#}"));
            return true;
        }
        if !self.store.network.active() || self.core.is_none() {
            return false;
        }
        let check = async {
            if self.store.network.manages_system() {
                self.network.verify()?;
            }
            let live: Settings = self.engine()?.pipe.get("/configs").await?;
            live.confirm_port(self.store.port, self.store.network.lan.as_ref())?;
            if self.network.state.tun {
                live.tun.confirm_live(self.config()?.tun.as_ref()).await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        let Err(error) = check else { return false };
        let shared = self.network.state.lan.is_some();
        self.store.network.disconnect();
        let result = if self.network.state.tun || shared {
            self.start_or_fallback().await
        } else {
            self.network.release_proxy()
        };
        self.network.inspect();
        let notice = if shared {
            "已关闭局域网连接并释放系统网络设置"
        } else {
            "已停止接管系统网络"
        };
        self.network.state.notice = Some(format!("{notice}。{error:#}"));
        self.state.error = result.err().map(|failure| format!("{failure:#}"));
        true
    }

    fn reply(&mut self, reply: oneshot::Sender<Result<()>>, result: Result<()>) {
        self.state.error = result.as_ref().err().map(|error| format!("{error:#}"));
        self.publish();
        let _ = reply.send(result);
    }

    async fn update_profiles(&mut self, updates: Vec<(usize, Profile)>) -> Result<()> {
        let mut candidate = self.store.clone();
        let mut active = false;
        for (index, mut next) in updates {
            next.mark_updated();
            let previous = &mut candidate.profiles[index];
            next.home_group = std::mem::take(&mut previous.home_group);
            next.choices = std::mem::take(&mut previous.choices);
            next.chains = std::mem::take(&mut previous.chains);
            next.mode = previous.mode;
            next.dns = previous.dns.clone();
            *previous = next;
            if index == self.store.active {
                active = true;
            } else {
                candidate.active = index;
                let config = candidate.compile()?;
                Core::validate(&self.options, &config.runtime).await?;
            }
        }
        candidate.active = self.store.active;
        if active {
            self.replace(candidate).await
        } else {
            self.persist_profiles(candidate).await
        }
    }

    async fn install_profile(&mut self, mut profile: Profile) -> Result<()> {
        profile.mark_updated();
        let mut store = self.store.clone();
        store.profiles.push(profile);
        store.active = store.profiles.len() - 1;
        self.replace(store).await
    }

    async fn move_profile(&mut self, from: usize, to: usize) -> Result<()> {
        let mut store = self.store.clone();
        ensure!(from < store.profiles.len() && to < store.profiles.len(), "配置已变更");
        if from == to {
            return Ok(());
        }
        let profile = store.profiles.remove(from);
        store.profiles.insert(to, profile);
        let current = store.active;
        store.active = if current == from {
            to
        } else if from < current && current <= to {
            current - 1
        } else if to <= current && current < from {
            current + 1
        } else {
            current
        };
        self.persist_profiles(store).await
    }

    async fn configure_profile(&mut self, input: ProfileInput) -> Result<()> {
        if let Some(index) = input.index {
            let mut store = self.store.clone();
            let item = store.profiles.get_mut(index).context("配置已移除")?;
            item.edit(&input.name, &input.description)?;
            self.persist_profiles(store).await
        } else {
            let mut profile = Profile::new(String::new(), crate::DEFAULT_PROFILE.to_owned());
            profile.edit(&input.name, &input.description)?;
            self.install_profile(profile).await
        }
    }

    async fn remove_profiles(&mut self, mut indexes: Vec<usize>) -> Result<()> {
        indexes.sort_unstable();
        indexes.dedup();
        let mut store = self.store.clone();
        ensure!(
            !indexes.is_empty() && indexes.iter().all(|&i| i < store.profiles.len() && i != store.active),
            "无法移除当前配置或不存在的配置"
        );
        store.active -= indexes.partition_point(|&i| i < store.active);
        for index in indexes.into_iter().rev() {
            store.profiles.remove(index);
        }
        self.persist_profiles(store).await
    }

    async fn persist_profiles(&mut self, store: Store) -> Result<()> {
        store.persist(&self.data_dir).await?;
        self.store = store;
        self.state.generation += 1;
        self.describe_profiles();
        Ok(())
    }

    async fn stop(&mut self, status: Status) -> Result<()> {
        self.probe = Probe::default();
        self.checks = crate::diagnostics::Checks::default();
        self.feeds = Feeds::new(None, Activity::Hidden);
        self.state = Snapshot {
            generation: self.state.generation + 1,
            status,
            ..Snapshot::default()
        };
        self.describe_profiles();
        let release = self.network.release_proxy();
        let stop = if let Some(core) = self.core.take() {
            if self.network.state.tun && !self.network.state.service_mode {
                let _ = tun::set(&core.pipe, None).await;
            }
            core.stop().await
        } else {
            Ok(())
        };
        let stop = if self.network.state.tun && stop.is_ok() {
            tun::wait_for_device(false).await
        } else {
            stop
        };
        self.network.state.tun = false;
        self.network.state.lan = None;
        self.network.state.service_mode = false;
        if release.is_err() || stop.is_err() {
            self.state.status = Status::Failed;
        }
        release.context("恢复 Windows 代理设置失败")?;
        stop
    }

    async fn start_or_fallback(&mut self) -> Result<()> {
        if let Err(error) = self.restart().await {
            if !self.store.network.service && !self.store.network.active() {
                return Err(error);
            }
            self.store.network.service = false;
            self.store.network.disconnect();
            self.network.state.notice = Some(format!("已回退到本地内核，未接管系统网络。{error:#}"));
            self.restart().await?;
        }
        Ok(())
    }

    async fn restart(&mut self) -> Result<()> {
        self.stop(Status::Starting).await?;
        self.publish();
        if let Err(error) = self.start_core().await {
            self.stop(Status::Failed).await?;
            return Err(error);
        }
        Ok(())
    }

    async fn start_core(&mut self) -> Result<()> {
        self.network.preflight(&self.store.network)?;
        let config = self.store.compile()?;
        check_port(self.store.port)?;
        let lan = self.store.network.lan.as_ref();
        let core = if self.store.network.service {
            self.network
                .platform()?
                .endpoint()?
                .launch(&config, self.store.port, lan.cloned())
                .await?
        } else {
            let endpoint = lan.map(|interface| interface.endpoint(self.store.port));
            Core::launch(&self.options, &config.runtime, endpoint).await?
        };
        self.network.state.service_mode = self.store.network.service;
        self.state.version.clone_from(&core.version);
        self.state.excluded = Arc::new(config.excluded.clone());
        self.state.chain_nodes = Arc::clone(&config.chain_nodes);
        self.state.config = Some(Arc::new(config));
        self.core = Some(core);
        let policy = RetryPolicy::fixed(
            NonZeroUsize::new(40).expect("positive attempts"),
            Duration::from_millis(75),
        );
        let loaded = retry_with_state(policy, &mut *self, |worker, _| {
            Box::pin(async {
                worker
                    .core
                    .as_mut()
                    .context("Mihomo is not running")
                    .and_then(Core::check)
                    .map_err(RetryError::Stop)?;
                worker.refresh().await.map_err(RetryError::Retry)
            })
        });
        timeout(Duration::from_secs(6), loaded)
            .await
            .context("等待内核加载配置超时")??;
        let mut changed = false;
        for (name, value) in &self.store.current().choices {
            let view = self.state.view.as_deref().context("Missing proxy view")?;
            if proxies::validate_selection(view, name, Some(value)).is_ok() {
                self.engine()?.pipe.select(name, Some(value)).await?;
                changed = true;
            }
        }
        if changed {
            self.read_proxies().await?;
        }
        if self.store.network.tun {
            self.network.preflight(&self.store.network)?;
            let pipe = &self.engine()?.pipe;
            let tun_config = self.config()?.tun.as_ref().context("缺少 TUN 配置")?;
            if let Err(error) = tun::set(pipe, Some(tun_config)).await {
                let _ = tun::set(pipe, None).await;
                return Err(error);
            }
            self.network.state.tun = true;
        }
        if self.store.network.proxy != ProxyMode::Off {
            self.network.apply_proxy(&self.store.network, self.store.port).await?;
        }
        self.network.state.lan.clone_from(&self.store.network.lan);
        self.state.status = Status::Running;
        self.subscribe();
        Ok(())
    }

    fn engine(&self) -> Result<&Core> {
        self.core.as_ref().context("Mihomo is not running")
    }

    fn config(&self) -> Result<&Config> {
        self.state.config.as_deref().context("No active configuration")
    }

    async fn refresh(&mut self) -> Result<()> {
        let engine = self.engine()?;
        let (settings, view, rules) = tokio::try_join!(
            engine.pipe.get::<Settings>("/configs"),
            proxies::load(&engine.pipe, &self.config()?.runtime, &self.state.chains),
            engine.pipe.get::<Rules>("/rules"),
        )?;
        settings.confirm_port(self.store.port, self.store.network.lan.as_ref())?;
        if self.state.status == Status::Starting {
            settings.confirm_start(self.config()?)?;
        }
        let runtime = &self.config()?.runtime;
        ensure!(view.direct.is_some(), "内核尚未加载基础节点");
        if let Some(groups) = runtime.get("proxy-groups").and_then(|value| value.as_sequence()) {
            for name in groups.iter().filter_map(|value| value.get("name")?.as_str()) {
                ensure!(proxies::group(&view, name).is_some(), "内核尚未加载代理组 “{name}”");
            }
        }
        if runtime
            .get("rules")
            .and_then(|value| value.as_sequence())
            .is_some_and(|items| !items.is_empty())
        {
            ensure!(!rules.rules.is_empty(), "内核尚未加载规则");
        }
        self.state.mode = settings.mode;
        self.state.view = Some(Arc::new(view));
        self.state.rules = Arc::new(rules.rules);
        Ok(())
    }

    async fn read_proxies(&mut self) -> Result<()> {
        self.state.view = Some(Arc::new(
            proxies::load(&self.engine()?.pipe, &self.config()?.runtime, &self.state.chains).await?,
        ));
        Ok(())
    }

    fn reset_checks(&mut self) {
        self.checks = crate::diagnostics::Checks::default();
        self.state.diagnostics = Arc::default();
    }

    async fn select(&mut self, name: &str, node: Option<&str>) -> Result<()> {
        let view = Arc::clone(self.state.view.as_ref().context("Missing proxy view")?);
        let profile = self.store.current();
        if let Some(chain) = profile.chains.get(name)
            && node == Some(chain.name.as_str())
        {
            if profile.active_chain(name).is_some()
                && proxies::selector_to_follow(&self.state, &self.config()?.runtime, name).is_none()
            {
                return Ok(());
            }
            let nodes = chain.nodes.iter().map(ToString::to_string).collect();
            return self.set_chain(name, ChainAction::Connect(nodes)).await;
        }
        let parent = if node.is_some() {
            proxies::selector_to_follow(&self.state, &self.config()?.runtime, name).map(str::to_owned)
        } else {
            None
        };
        if profile.active_chain(name).is_some()
            || parent
                .as_deref()
                .is_some_and(|group| profile.active_chain(group).is_some())
        {
            proxies::validate_selection(&view, name, node)?;
            let mut store = self.store.clone();
            let profile = store.current_mut();
            profile.choose(name, node);
            if let Some(parent) = parent {
                profile.choose(&parent, Some(name));
            }
            return self.replace(store).await;
        }
        self.select_one(name, node).await?;
        let follow = match parent.as_deref() {
            Some(selector) => self.select_one(selector, Some(name)).await,
            None => Ok(()),
        };
        let saved = self.store.save_applied(&self.data_dir).await;
        if self.store.close_previous {
            let current = self.state.view.as_deref().context("Missing proxy view")?;
            let names = std::iter::once(name).chain(parent.as_deref());
            proxies::close_previous(&self.engine()?.pipe, &view, current, names)
                .await
                .context("Selection changed but old connections could not be closed")?;
        }
        saved?;
        follow.context("Selection changed but the parent group was not updated")
    }

    async fn select_one(&mut self, name: &str, node: Option<&str>) -> Result<()> {
        let view = self.state.view.as_deref().context("Missing proxy view")?;
        proxies::validate_selection(view, name, node)?;
        let result = self.engine()?.pipe.select(name, node).await;
        self.reset_checks();
        self.read_proxies().await.context("Could not confirm proxy selection")?;
        result?;
        let group = self
            .state
            .view
            .as_deref()
            .and_then(|view| proxies::group(view, name))
            .context("Proxy group disappeared")?;
        let actual = if group.proxy_type == "URLTest" {
            group.fixed.as_deref().filter(|s| !s.is_empty())
        } else {
            group.now.as_deref()
        };
        ensure!(actual == node, "Mihomo returned a different selection");
        self.store.current_mut().choose(name, node);
        Ok(())
    }

    async fn set_chain(&mut self, name: &str, action: ChainAction) -> Result<()> {
        let mut store = self.store.clone();
        let profile = store.current_mut();
        let inactive_delete = matches!(action, ChainAction::Delete) && profile.active_chain(name).is_none();
        if matches!(action, ChainAction::Connect(_))
            && let Some(parent) = proxies::selector_to_follow(&self.state, &self.config()?.runtime, name)
        {
            profile.choose(parent, Some(name));
        }
        profile.configure_chain(&self.state, name, action)?;
        if inactive_delete {
            store.persist(&self.data_dir).await?;
            self.store = store;
            self.describe_profiles();
            return self.read_proxies().await;
        }
        self.replace(store).await
    }

    async fn set_mode(&mut self, mode: Mode) -> Result<()> {
        let pipe = &self.engine()?.pipe;
        let result = pipe.send(Method::PATCH, "/configs", Some(json!({"mode":mode}))).await;
        self.state.mode = pipe.get::<Settings>("/configs").await?.mode;
        self.reset_checks();
        result?;
        ensure!(self.state.mode == mode, "Mihomo returned a different mode");
        self.store.current_mut().mode = Some(mode);
        self.store.save_applied(&self.data_dir).await
    }

    async fn replace(&mut self, candidate: Store) -> Result<()> {
        self.network.preflight(&candidate.network)?;
        if let Some(lan) = &candidate.network.lan
            && (self.network.state.lan.as_ref() != Some(lan) || self.store.port != candidate.port)
        {
            let endpoint = lan.endpoint(candidate.port);
            tokio::net::TcpSocket::new_v4()?
                .bind(endpoint.into())
                .with_context(|| format!("局域网地址 {endpoint} 不可用，请检查网卡和端口占用"))?;
        }
        let config = candidate.compile()?;
        Core::validate(&self.options, &config.runtime).await?;
        let previous = std::mem::replace(&mut self.store, candidate);
        let was_running = self.core.is_some();
        let result = async {
            self.restart().await?;
            self.store.persist(&self.data_dir).await
        }
        .await;
        if let Err(error) = result {
            self.store = previous;
            let restored = if was_running {
                self.start_or_fallback().await
            } else {
                self.stop(Status::Stopped).await
            };
            restored.with_context(|| format!("{error:#}. Could not restore the previous profile"))?;
            return Err(error);
        }
        Ok(())
    }

    async fn save_network(&mut self, settings: NetworkSettings) -> Result<()> {
        let mut candidate = self.store.clone();
        candidate.network = settings;
        candidate.persist(&self.data_dir).await?;
        self.store = candidate;
        Ok(())
    }

    async fn change_proxy(&mut self, settings: NetworkSettings) -> Result<()> {
        let mode = settings.proxy;
        if mode == ProxyMode::Off && self.network.mode() == ProxyMode::Off {
            return self.save_network(settings).await;
        }
        self.network.platform()?;
        if mode != ProxyMode::Off {
            self.network.preflight(&settings)?;
            self.core.as_mut().context("请先启动内核")?.check()?;
            if self.store.port == 0 {
                check_port(crate::DEFAULT_PORT)?;
                let mut candidate = self.store.clone();
                candidate.network = settings;
                candidate.port = crate::DEFAULT_PORT;
                return self.replace(candidate).await;
            }
            let live: Settings = self.engine()?.pipe.get("/configs").await?;
            live.confirm_port(self.store.port, self.store.network.lan.as_ref())?;
        }
        let result = async {
            self.network.apply_proxy(&settings, self.store.port).await?;
            self.save_network(settings).await
        }
        .await;
        if let Err(error) = result {
            if mode == ProxyMode::Off {
                self.store.network.proxy = self.network.mode();
            } else if let Err(rollback) = self.network.apply_proxy(&self.store.network, self.store.port).await {
                self.store.network.proxy = self.network.mode();
                return Err(rollback).with_context(|| format!("{error:#}，未能恢复代理"));
            }
            return Err(error);
        }
        Ok(())
    }

    async fn restart_after_disable(&mut self) -> Result<()> {
        let restart = self.start_or_fallback().await;
        let saved = self.store.persist(&self.data_dir).await;
        restart?;
        saved.context("已停用，但无法保存设置，下次启动可能恢复原设置")
    }

    async fn network_command(&mut self, command: Command) -> Result<()> {
        let mut settings = self.store.network.clone();
        match command {
            Command::SetLan(lan) => {
                self.network.platform()?;
                self.engine()?;
                if settings.lan == lan {
                    return Ok(());
                }
                if lan.is_none() {
                    self.store.network.lan = None;
                    return self.start_or_fallback().await;
                }
                let mut candidate = self.store.clone();
                candidate.network.lan = lan;
                if candidate.port == 0 {
                    check_port(crate::DEFAULT_PORT)?;
                    candidate.port = crate::DEFAULT_PORT;
                }
                return self.replace(candidate).await;
            }
            Command::SetSystemProxy(mode) => {
                self.network.platform()?;
                settings.proxy = mode;
                return self.change_proxy(settings).await;
            }
            Command::SetBypass(input) => {
                proxy::bypass_list(&input)?;
                settings.bypass = input.trim().to_owned();
                return self.change_proxy(settings).await;
            }
            Command::ResumeNetwork(enabled) => {
                self.network.platform()?;
                settings.resume = enabled;
                return self.save_network(settings).await;
            }
            Command::SetTunStack(stack) => {
                settings.stack = stack;
                if !settings.tun {
                    return self.save_network(settings).await;
                }
            }
            Command::SetTunRouting(routing) => {
                routing.validate()?;
                settings.routing = routing;
                if !settings.tun {
                    return self.save_network(settings).await;
                }
            }
            Command::SetTunDns(dns) => {
                dns.validate()?;
                let mut candidate = self.store.clone();
                candidate.current_mut().dns = dns;
                if settings.tun {
                    return self.replace(candidate).await;
                }
                candidate.persist(&self.data_dir).await?;
                self.store = candidate;
                return Ok(());
            }
            Command::SetTun(enabled) => {
                self.network.platform()?;
                self.engine()?;
                settings.tun = enabled;
                if !enabled {
                    self.store.network = settings;
                    return self.restart_after_disable().await;
                }
            }
            Command::SetServiceMode(enabled) => {
                self.network.platform()?;
                settings.service = enabled;
                if !enabled {
                    if !self.network.state.elevated {
                        settings.tun = false;
                    }
                    self.store.network = settings;
                    return self.restart_after_disable().await;
                }
            }
            _ => unreachable!(),
        }
        let mut candidate = self.store.clone();
        candidate.network = settings;
        self.replace(candidate).await
    }

    async fn set_port(&mut self, port: u16) -> Result<()> {
        if port == self.store.port && self.core.is_some() {
            return Ok(());
        }
        check_port(port)?;
        if port == 0 {
            self.store.port = 0;
            self.store.network.proxy = ProxyMode::Off;
            self.store.network.lan = None;
            return self.restart_after_disable().await;
        }
        let mut store = self.store.clone();
        store.port = port;
        self.replace(store).await
    }

    async fn profile_command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::SaveProfile(source) => {
                let mut store = self.store.clone();
                let profile = store.current_mut();
                profile.source = source.into();
                profile.mark_updated();
                profile.mode = None;
                self.replace(store).await
            }
            Command::NewProfile(name) => {
                self.configure_profile(ProfileInput {
                    name,
                    ..ProfileInput::default()
                })
                .await
            }
            Command::ConfigureProfile(input) => self.configure_profile(input).await,
            Command::MoveProfile { from, to } => self.move_profile(from, to).await,
            Command::ImportFile(path) => {
                let profile = tokio::task::spawn_blocking(move || Profile::import(&path)).await??;
                self.install_profile(profile).await
            }
            Command::ActivateProfile(index) => {
                let mut store = self.store.clone();
                ensure!(index < store.profiles.len(), "Unknown profile");
                store.active = index;
                self.replace(store).await
            }
            Command::RemoveProfile(index) => self.remove_profiles(vec![index]).await,
            Command::RemoveProfiles(indexes) => self.remove_profiles(indexes).await,
            _ => unreachable!(),
        }
    }

    async fn execute(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Refresh => self.refresh().await,
            Command::Restart => self.start_or_fallback().await,
            Command::Stop => {
                let active = self.store.network.active();
                self.store.network.disconnect();
                self.stop(Status::Stopped).await?;
                if active {
                    self.store.persist(&self.data_dir).await?;
                }
                Ok(())
            }
            Command::ManageService(_) => unreachable!(),
            Command::InspectNetwork => {
                self.network.state.notice = None;
                self.inspect_network().await
            }
            Command::SetSystemProxy(_)
            | Command::SetLan(_)
            | Command::SetTun(_)
            | Command::SetTunStack(_)
            | Command::SetTunRouting(_)
            | Command::SetTunDns(_)
            | Command::SetBypass(_)
            | Command::SetServiceMode(_)
            | Command::ResumeNetwork(_) => {
                let result = self.network_command(command).await;
                if result.is_ok() {
                    self.network.state.notice = None;
                }
                self.network.inspect();
                result
            }
            Command::SetMode(mode) => self.set_mode(mode).await,
            Command::SetDark(_)
            | Command::SetLayout(_)
            | Command::SetHomeGroup(_)
            | Command::SetShortcut(_)
            | Command::FollowParent(_)
            | Command::ClosePrevious(_) => {
                let mut store = self.store.clone();
                match command {
                    Command::SetDark(value) => {
                        store.layout.follow_system = false;
                        store.dark = value;
                    }
                    Command::SetLayout(value) => store.layout = value,
                    Command::SetHomeGroup(value) => store.current_mut().home_group = value,
                    Command::SetShortcut(value) => store.shortcut = value,
                    Command::FollowParent(value) => store.follow_parent = value,
                    Command::ClosePrevious(value) => store.close_previous = value,
                    _ => unreachable!(),
                }
                store.persist(&self.data_dir).await?;
                self.store = store;
                self.describe_profiles();
                Ok(())
            }
            Command::Select { group, node } => self.select(&group, node.as_deref()).await,
            Command::SetChain { group, action } => self.set_chain(&group, action).await,
            Command::Check(check) => {
                self.engine()?;
                self.checks.start(self.store.port, check, &mut self.state.diagnostics)
            }
            Command::CancelCheck => {
                self.checks.apply(None, &mut self.state.diagnostics);
                Ok(())
            }
            Command::MeasureDelay { group, filter, url } => {
                let pipe = self.engine()?.pipe.clone();
                let view = self.state.view.as_deref().context("Missing proxy view")?;
                self.state.delay = Some(self.probe.start(pipe, view, group, Scope::Search(&filter), &url)?);
                Ok(())
            }
            Command::MeasureNode { group, node, url } => {
                let pipe = self.engine()?.pipe.clone();
                let view = self.state.view.as_deref().context("Missing proxy view")?;
                self.state.delay =
                    Some(
                        self.probe
                            .start(pipe, view, group, Scope::One(&node, self.state.delay.as_deref()), &url)?,
                    );
                Ok(())
            }
            Command::CancelDelay => {
                self.probe.cancel(&mut self.state.delay);
                Ok(())
            }
            Command::SetPort(port) => self.set_port(port).await,
            Command::Subscribe(_) | Command::UpdateSubscription | Command::UpdateSubscriptions(_) => unreachable!(),
            Command::SaveProfile(_)
            | Command::NewProfile(_)
            | Command::ConfigureProfile(_)
            | Command::MoveProfile { .. }
            | Command::ImportFile(_)
            | Command::ActivateProfile(_)
            | Command::RemoveProfile(_)
            | Command::RemoveProfiles(_) => self.profile_command(command).await,
            Command::CloseConnection(id) => self.engine()?.pipe.close_connection(id.as_deref()).await,
            Command::ClearClosed => {
                self.state.closed.clear();
                Ok(())
            }
            Command::ClearLogs => {
                self.state.logs.clear();
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, Settings, Store};

    #[test]
    fn initial_rule_mode_is_not_ready_for_a_saved_global_profile() -> anyhow::Result<()> {
        let mut store = Store::default();
        store.current_mut().mode = Some(Mode::Global);
        let config = store.compile()?;
        let mut status: Settings = serde_json::from_str(
            r#"{"mode":"rule","mixed-port":0,"allow-lan":false,"bind-address":"127.0.0.1","tun":{"enable":false}}"#,
        )?;
        assert!(status.confirm_port(17897, None).is_err());
        status.confirm_port(0, None)?;
        assert!(status.confirm_start(&config).is_err());
        status.mode = Mode::Global;
        status.confirm_start(&config)
    }
}
