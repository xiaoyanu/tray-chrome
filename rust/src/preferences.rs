use crate::data;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};
use url::Url;

pub const START_PAGE: &str = "https://traychrome.invalid/";
pub const BLANK_PAGE: &str = "traychrome:blank";
pub const DEFAULT_ICON: &str = "pack://application:,,,/Resources/Ampeross-Ampola-Chrome.ico";
pub(super) const DEFAULT_CORNER_RADIUS: u8 = 8;
pub(super) const FILE_NAME: &str = "browser-settings.json";
pub(super) const TIMER: usize = 82;
pub const ICONS: [(&str, &str); 5] = [
    ("default", DEFAULT_ICON),
    (
        "dingding",
        "pack://application:,,,/Resources/alternative-icons/dingding.ico",
    ),
    (
        "feishu",
        "pack://application:,,,/Resources/alternative-icons/feishu.ico",
    ),
    (
        "wecom",
        "pack://application:,,,/Resources/alternative-icons/wecom.ico",
    ),
    (
        "weixin",
        "pack://application:,,,/Resources/alternative-icons/weixin.ico",
    ),
];

pub const QUICK_ACTIONS: [&str; 10] = [
    "bookmarks",
    "history",
    "pin",
    "zoom",
    "opacity",
    "browser",
    "ua",
    "theme",
    "proxy",
    "settings",
];

pub fn default_toolbar() -> Vec<String> {
    ["bookmarks", "history", "pin", "zoom", "settings"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

pub fn homepage(value: &str) -> io::Result<String> {
    let value = value.trim();
    if matches!(value, START_PAGE | BLANK_PAGE | "about:blank") {
        return Ok(if value == "about:blank" {
            BLANK_PAGE
        } else {
            value
        }
        .into());
    }
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(invalid("请填写有效的 HTTP / HTTPS 首页网址"));
    }
    let url = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    Url::parse(&url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .map(|url| url.to_string())
        .ok_or_else(|| invalid("请填写有效的 HTTP / HTTPS 首页网址"))
}

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SearchEngine {
    #[default]
    Google,
    Bing,
    Baidu,
    DuckDuckGo,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub mobile: bool,
    pub default_zoom: f64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub site_zooms: BTreeMap<String, f64>,
    pub proxy: Proxy,
    pub dark_theme: bool,
    pub adblock: crate::adblock::Config,
    pub home: String,
    pub search_engine: SearchEngine,
    pub bottom_toolbar: Vec<String>,
    pub address_at_top: bool,
    pub rounded: bool,
    pub radius: u8,
    pub page_rounded: bool,
    pub icon: String,
    pub animation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<u8>,
    pub boss_enabled: bool,
    pub boss_hotkey: String,
    pub lock_hotkey: String,
    pub pause_on_boss: bool,
    pub privacy: crate::privacy::Settings,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mobile: true,
            default_zoom: 0.8,
            site_zooms: BTreeMap::new(),
            proxy: Proxy::default(),
            dark_theme: false,
            adblock: crate::adblock::Config::default(),
            home: START_PAGE.into(),
            search_engine: SearchEngine::default(),
            bottom_toolbar: default_toolbar(),
            address_at_top: false,
            rounded: true,
            radius: DEFAULT_CORNER_RADIUS,
            page_rounded: true,
            icon: DEFAULT_ICON.into(),
            animation: true,
            opacity: None,
            boss_enabled: true,
            boss_hotkey: "Alt+X".into(),
            lock_hotkey: "Ctrl+Alt+L".into(),
            pause_on_boss: true,
            privacy: crate::privacy::Settings::default(),
        }
    }
}

impl Preferences {
    pub fn corner_radius(&self) -> u8 {
        if self.rounded {
            self.radius
        } else {
            0
        }
    }

    pub fn load(root: &Path) -> io::Result<Self> {
        let mut prefs: Self = data::read_json(&root.join(FILE_NAME))?;
        prefs.normalize();
        Ok(prefs)
    }

    pub fn update(
        root: &Path,
        apply: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<Self> {
        data::update_json(&root.join(FILE_NAME), |prefs: &mut Self| {
            prefs.normalize();
            apply(prefs)?;
            Ok(prefs.clone())
        })
    }

    pub fn changed(root: &Path, snapshot: &mut Option<Vec<u8>>) -> io::Result<Option<Self>> {
        let bytes = match fs::read(root.join(FILE_NAME)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                *snapshot = None;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if snapshot.as_ref() == Some(&bytes) {
            return Ok(None);
        }
        let bytes = snapshot.insert(bytes);
        let mut prefs: Self = data::parse_json(bytes)?;
        prefs.normalize();
        Ok(Some(prefs))
    }

    fn normalize(&mut self) {
        self.home = homepage(&self.home).unwrap_or_else(|_| START_PAGE.into());
        self.opacity = self.opacity.filter(|value| (1..=100).contains(value));
        self.privacy.normalize();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Proxy {
    pub enabled: bool,
    pub address: String,
}

impl Default for Proxy {
    fn default() -> Self {
        Self {
            enabled: false,
            address: "127.0.0.1:7890".into(),
        }
    }
}

impl Proxy {
    pub fn parse(enabled: bool, address: &str) -> io::Result<Self> {
        let address = address.trim();
        if address.is_empty() && !enabled {
            return Ok(Self {
                enabled,
                address: String::new(),
            });
        }
        let error = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "请输入有效的代理地址，例如 127.0.0.1:7890 或 socks5://127.0.0.1:1080",
            )
        };
        if address.chars().any(|c| c.is_whitespace() || c.is_control())
            || address.contains(['"', '\\', ';', '=', '%', '@'])
        {
            return Err(error());
        }
        let (scheme, authority) = address.split_once("://").unwrap_or(("http", address));
        if !matches!(scheme, "http" | "https" | "socks4" | "socks5")
            || authority.contains(['/', '?', '#'])
        {
            return Err(error());
        }
        let (host, port) = authority.rsplit_once(':').ok_or_else(error)?;
        let port: u16 = port.parse().map_err(|_| error())?;
        let host = url::Host::parse(host).map_err(|_| error())?;
        if port == 0 {
            return Err(error());
        }
        let address = if scheme == "http" {
            format!("{host}:{port}")
        } else {
            format!("{scheme}://{host}:{port}")
        };
        Ok(Self { enabled, address })
    }

    pub fn active(&self) -> Option<&str> {
        self.enabled.then_some(self.address.as_str())
    }
}

pub(super) fn site(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(url.host_str()?.to_owned())
}

impl Preferences {
    pub fn zoom_for(&self, root: &Path, site: &str) -> f64 {
        self.site_zooms
            .get(site)
            .copied()
            .or_else(|| {
                // Existing Rust profiles stored overrides in a separate file.
                data::read_json::<BTreeMap<String, f64>>(&root.join("site-zoom.json"))
                    .ok()?
                    .get(site)
                    .copied()
            })
            .filter(|value| (0.3..=3.0).contains(value))
            .unwrap_or(self.default_zoom)
    }
}

pub(super) fn parse_zoom(input: &str) -> Option<f64> {
    let percent: f64 = input.trim().trim_end_matches('%').trim_end().parse().ok()?;
    (30.0..=300.0).contains(&percent).then_some(percent / 100.0)
}

pub(super) fn zoom_text(factor: f64) -> String {
    format!("{:.2}", factor * 100.0)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homepage_accepts_local_sites_and_rejects_other_schemes() {
        assert_eq!(
            homepage(" localhost:8080/page ").unwrap(),
            "https://localhost:8080/page"
        );
        assert_eq!(homepage("about:blank").unwrap(), BLANK_PAGE);
        assert_eq!(homepage(START_PAGE).unwrap(), START_PAGE);
        for invalid in [
            "",
            "file:///private",
            "javascript:alert(1)",
            "https://",
            "https://example.test\n/",
        ] {
            assert!(homepage(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn zoom_is_host_scoped_and_accepts_fractional_percent() {
        assert_eq!(
            site("https://Example.com:8443/a"),
            site("http://example.com/b")
        );
        assert_ne!(site("https://sub.example.com"), site("https://example.com"));
        assert_eq!(site("about:blank"), None);
        for (input, expected) in [
            (" 125.5% ", Some(1.255)),
            ("30", Some(0.3)),
            ("300", Some(3.0)),
            ("29.9", None),
            ("300.1", None),
            ("NaN", None),
            ("inf", None),
        ] {
            assert_eq!(parse_zoom(input), expected, "{input}");
        }
        assert_eq!(zoom_text(0.8), "80");
        assert_eq!(zoom_text(1.255), "125.5");
    }

    #[test]
    fn proxy_accepts_explicit_ports_and_rejects_extra_arguments() {
        for (input, expected) in [
            ("127.0.0.1:7890", "127.0.0.1:7890"),
            ("http://PROXY.example:80", "proxy.example:80"),
            ("socks5://[::1]:1080", "socks5://[::1]:1080"),
        ] {
            assert_eq!(Proxy::parse(true, input).unwrap().active(), Some(expected));
        }
        for input in [
            "localhost",
            "localhost:0",
            "http://",
            "http://x:80/path",
            "a:80 --no-proxy-server",
            "a:80;direct://",
            "http://name:pass@x:80",
            "file://x:80",
        ] {
            assert!(Proxy::parse(true, input).is_err(), "{input}");
        }
        assert!(Proxy::parse(false, "").unwrap().active().is_none());
    }
}
