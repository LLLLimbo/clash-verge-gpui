use std::{collections::HashMap, sync::Arc};

use anyhow::Result;
use clash_verge_app::{Command, ProxyMode, Snapshot, Status, can_select, member_name};
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};

use crate::shell::{Event, MODES, TITLE};

type Actions = HashMap<String, Event>;

pub(super) struct Tray {
    icon: TrayIcon,
    actions: Actions,
}

impl Tray {
    pub(super) fn new(sender: UnboundedSender<Event>, state: &Snapshot) -> Result<Self> {
        let menu_sender = sender.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let _ = menu_sender.send(Event::Menu(event.id.0));
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = sender.send(Event::Show);
            }
        }));
        let (menu, actions) = build(state)?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(TITLE)
            .with_icon(Icon::from_resource(1, Some((32, 32)))?)
            .with_menu_on_left_click(false)
            .with_menu(Box::new(menu))
            .build()?;
        Ok(Self { icon, actions })
    }

    pub(super) fn update(&mut self, state: &Snapshot) -> Result<()> {
        let (menu, actions) = build(state)?;
        self.icon.set_menu(Some(Box::new(menu)));
        self.actions = actions;
        let text = if state.status == Status::Running {
            let proxy = match state.network.proxy {
                ProxyMode::Off => "系统代理关",
                ProxyMode::Manual => "系统代理开",
                ProxyMode::Pac => "PAC",
            };
            let tun = if state.network.tun { "TUN 开" } else { "TUN 关" };
            let engine = if state.network.service_mode {
                "服务模式"
            } else {
                "本地"
            };
            let lan = state.network.lan.as_ref().map_or_else(String::new, |lan| {
                format!("  ·  局域网 {}", lan.endpoint(state.mixed_port))
            });
            format!("{TITLE}  ·  {engine}  ·  {proxy}  ·  {tun}{lan}")
        } else {
            format!("{TITLE}  ·  内核未运行")
        };
        self.icon.set_tooltip(Some(text))?;
        Ok(())
    }

    pub(super) fn action(&self, id: &str) -> Option<Event> {
        self.actions.get(id).cloned()
    }
}

fn item(actions: &mut Actions, label: &str, event: Event) -> MenuItem {
    let item = MenuItem::new(label.replace('&', "&&"), true, None);
    actions.insert(item.id().0.clone(), event);
    item
}

fn marked(name: &str, selected: bool) -> String {
    format!("{}  {name}", if selected { "✓" } else { "　" })
}

fn network_menu(menu: &Menu, state: &Snapshot, actions: &mut Actions) -> Result<()> {
    let network = &state.network;
    let run = |command| Event::Run(state.generation, command);
    if state.status == Status::Running {
        let active = network.proxy;
        let proxy = Submenu::new("系统代理", active != ProxyMode::Off || network.can_take_over());
        for (mode, label) in [
            (ProxyMode::Off, "关闭"),
            (ProxyMode::Manual, "手动代理"),
            (ProxyMode::Pac, "PAC 自动配置"),
        ] {
            let label = marked(label, mode == active);
            if mode == active || (mode != ProxyMode::Off && !network.can_take_over()) {
                proxy.append(&MenuItem::new(label, false, None))?;
            } else {
                proxy.append(&item(actions, &label, run(Command::SetSystemProxy(mode))))?;
            }
        }
        menu.append(&proxy)?;
        if let Some(lan) = &network.lan {
            let label = format!("关闭局域网连接  ·  {}", lan.endpoint(state.mixed_port));
            menu.append(&item(actions, &label, run(Command::SetLan(None))))?;
        } else if let [lan] = network.interfaces.as_slice() {
            menu.append(&item(
                actions,
                "允许局域网连接…",
                run(Command::SetLan(Some(lan.clone()))),
            ))?;
        } else if !network.interfaces.is_empty() {
            menu.append(&item(actions, "选择局域网网卡…", Event::Network))?;
        }
        let label = marked("虚拟网卡 · TUN", network.tun);
        if network.tun || network.can_tun() {
            menu.append(&item(actions, &label, run(Command::SetTun(!network.tun))))?;
        } else {
            menu.append(&MenuItem::new(label, false, None))?;
        }
    }
    menu.append(&item(actions, "网络与服务设置…", Event::Network))?;
    menu.append(&PredefinedMenuItem::separator())?;
    Ok(())
}

fn build(state: &Snapshot) -> Result<(Menu, Actions)> {
    let menu = Menu::new();
    let mut actions = HashMap::new();
    let run = |command| Event::Run(state.generation, command);
    menu.append(&item(&mut actions, "打开 Clash Verge GPUI", Event::Show))?;
    menu.append(&PredefinedMenuItem::separator())?;
    network_menu(&menu, state, &mut actions)?;
    if let Some(view) = &state.view {
        let modes = Submenu::new("运行模式", true);
        for (mode, label) in MODES {
            modes.append(&item(
                &mut actions,
                &marked(label, mode == state.mode),
                run(Command::SetMode(mode)),
            ))?;
        }
        menu.append(&modes)?;
        let groups = Submenu::new("选择代理", true);
        for group in view
            .groups
            .iter()
            .chain(&view.global)
            .filter(|group| group.hidden != Some(true) && can_select(group))
            .take(40)
        {
            let current = group.now.as_deref().unwrap_or_default();
            let choices = Submenu::new(format!("{}   ·   {current}", group.name).replace('&', "&&"), true);
            let select = |node| {
                run(Command::Select {
                    group: group.name.to_string(),
                    node,
                })
            };
            if group.proxy_type == "URLTest" {
                choices.append(&item(
                    &mut actions,
                    &marked("自动选择", group.fixed.as_deref().is_none_or(str::is_empty)),
                    select(None),
                ))?;
            }
            for member in group.members.iter().take(60) {
                let name = member_name(member);
                choices.append(&item(
                    &mut actions,
                    &marked(name, name == current),
                    select(Some(name.to_owned())),
                ))?;
            }
            if group.members.len() > 60 {
                choices.append(&item(
                    &mut actions,
                    "查看全部节点…",
                    Event::ShowGroup(group.name.to_string()),
                ))?;
            }
            groups.append(&choices)?;
        }
        menu.append(&groups)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&item(&mut actions, "停止内核", run(Command::Stop)))?;
    }
    let label = if state.status == Status::Running {
        "重启内核"
    } else {
        "启动内核"
    };
    menu.append(&item(&mut actions, label, run(Command::Restart)))?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item(&mut actions, "退出", Event::Quit))?;
    Ok((menu, actions))
}

#[cfg(test)]
mod tests {
    use super::{Event, build};
    use anyhow::{Context as _, Result};
    use clash_verge_app::{Command, Options, ProxyMode, ServiceStatus, Session, Snapshot, Status, group};
    use std::time::Duration;
    use tokio::{runtime::Handle, time::timeout};
    use tray_icon::menu::MenuItemKind;

    #[test]
    fn network_actions_match_confirmed_access_and_allow_releasing_our_settings() -> Result<()> {
        let mut state = Snapshot {
            status: Status::Running,
            generation: 42,
            ..Default::default()
        };
        let actions = |state: &Snapshot| -> Result<(usize, usize, usize)> {
            let (_, actions) = build(state)?;
            let mut counts = (0, 0, 0);
            for event in actions.values() {
                match event {
                    Event::Run(42, Command::SetSystemProxy(ProxyMode::Manual | ProxyMode::Pac)) => counts.0 += 1,
                    Event::Run(42, Command::SetTun(true)) => counts.1 += 1,
                    Event::Run(42, Command::SetTun(false) | Command::SetSystemProxy(ProxyMode::Off)) => counts.2 += 1,
                    _ => {}
                }
            }
            Ok(counts)
        };
        assert_eq!(actions(&state)?, (0, 0, 0));
        state.network.service = ServiceStatus::Missing;
        assert_eq!(actions(&state)?, (2, 0, 0));
        state.network.service = ServiceStatus::Running;
        state.network.service_mode = true;
        assert_eq!(actions(&state)?, (2, 1, 0));
        state.network.conflict = Some("Other client".into());
        assert_eq!(actions(&state)?, (0, 0, 0));
        state.network.proxy = ProxyMode::Manual;
        state.network.tun = true;
        assert_eq!(actions(&state)?, (0, 0, 2));
        Ok(())
    }

    fn choice(state: &Snapshot, node: &str) -> Result<(bool, Event)> {
        let (menu, actions) = build(state)?;
        let entries = menu.items();
        let groups = entries
            .iter()
            .filter_map(MenuItemKind::as_submenu)
            .find(|submenu| submenu.text() == "选择代理")
            .context("Missing proxy menu")?;
        let children = groups.items();
        let choices = children
            .iter()
            .filter_map(MenuItemKind::as_submenu)
            .find(|submenu| submenu.text().starts_with("默认策略"))
            .context("Missing group")?;
        let items = choices.items();
        let item = items
            .iter()
            .filter_map(MenuItemKind::as_menuitem)
            .find(|item| item.text().ends_with(node))
            .context("Missing node")?;
        let action = actions.get(&item.id().0).context("Missing action")?;
        Ok((item.text().starts_with('✓'), action.clone()))
    }

    #[tokio::test]
    #[ignore = "requires MIHOMO_TEST_BINARY"]
    async fn menu_and_window_share_confirmed_selections() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let session = Session::start(
            &Handle::current(),
            Options {
                binary: std::env::var_os("MIHOMO_TEST_BINARY").context("Missing binary")?.into(),
                data_dir: dir.path().to_owned(),
            },
        )?;
        let client = &session.client;
        let mut states = client.subscribe();
        timeout(
            Duration::from_secs(15),
            states.wait_for(|s| s.status != Status::Starting),
        )
        .await??;
        let ready = client.current();
        let (marked, Event::Run(generation, command)) = choice(&ready, "REJECT")? else {
            anyhow::bail!("Menu action did not target the core");
        };
        assert!(!marked);
        client.request(generation, command)?.await??;
        let updated = client.current();
        let view = updated.view.as_deref().context("Missing proxy view")?;
        assert_eq!(
            group(view, "默认策略").context("Missing group")?.now.as_deref(),
            Some("REJECT")
        );
        assert!(choice(&updated, "REJECT")?.0);
        client
            .request(
                generation,
                Command::Select {
                    group: "默认策略".to_owned(),
                    node: Some("DIRECT".to_owned()),
                },
            )?
            .await??;
        assert!(choice(&client.current(), "DIRECT")?.0);
        assert!(!choice(&client.current(), "REJECT")?.0);
        session.shutdown().await
    }
}
