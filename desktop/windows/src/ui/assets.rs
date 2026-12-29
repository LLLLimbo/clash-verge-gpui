use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

use gpui::{AssetSource, SharedString};

pub(crate) struct Assets;

static ICONS: LazyLock<HashMap<&str, &[u8]>> = LazyLock::new(|| {
    let mut icons: HashMap<_, _> = include_str!("../../assets/material.txt")
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(name, svg)| (name, svg.as_bytes()))
        .collect();
    icons.insert("cat", include_bytes!("../../../../src/assets/image/icon_light.svg"));
    icons.insert("wordmark", include_bytes!("../../../../src/assets/image/logo.svg"));
    icons.insert(
        "nav-home",
        include_bytes!("../../../../src/assets/image/itemicon/home.svg"),
    );
    icons.insert(
        "nav-proxies",
        include_bytes!("../../../../src/assets/image/itemicon/proxies.svg"),
    );
    icons.insert(
        "nav-profiles",
        include_bytes!("../../../../src/assets/image/itemicon/profiles.svg"),
    );
    icons.insert(
        "nav-connections",
        include_bytes!("../../../../src/assets/image/itemicon/connections.svg"),
    );
    icons.insert(
        "nav-rules",
        include_bytes!("../../../../src/assets/image/itemicon/rules.svg"),
    );
    icons.insert(
        "nav-logs",
        include_bytes!("../../../../src/assets/image/itemicon/logs.svg"),
    );
    icons.insert(
        "nav-unlock",
        include_bytes!("../../../../src/assets/image/itemicon/unlock.svg"),
    );
    icons.insert(
        "nav-settings",
        include_bytes!("../../../../src/assets/image/itemicon/settings.svg"),
    );
    icons.insert(
        "site-apple",
        include_bytes!("../../../../src/assets/image/test/apple.svg"),
    );
    icons.insert(
        "site-github",
        include_bytes!("../../../../src/assets/image/test/github.svg"),
    );
    icons.insert(
        "site-google",
        include_bytes!("../../../../src/assets/image/test/google.svg"),
    );
    icons.insert(
        "site-youtube",
        include_bytes!("../../../../src/assets/image/test/youtube.svg"),
    );
    icons
});

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path.strip_prefix("verge/").and_then(|rest| rest.strip_suffix(".svg")) {
            if let Some(bytes) = ICONS.get(name) {
                return Ok(Some(Cow::Borrowed(bytes)));
            }
            return gpui_kit_assets::AllAssets.load(&format!("icons/{name}.svg"));
        }
        gpui_kit_assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut paths = gpui_kit_assets::AllAssets.list(path)?;
        paths.extend(
            ICONS
                .keys()
                .map(|name| format!("verge/{name}.svg"))
                .filter(|key| key.starts_with(path))
                .map(SharedString::from),
        );
        Ok(paths)
    }
}
