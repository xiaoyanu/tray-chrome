use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, rc::Rc};
use webview2_com::{
    CoTaskMemPWSTR, Microsoft::Web::WebView2::Win32::*, WebResourceRequestedEventHandler,
};
use windows::{
    core::{w, Interface, Result, PCWSTR, PWSTR},
    Win32::System::Com::IStream,
};

const DEFAULT_RULES: &[&str] = &[
    "||doubleclick.net^",
    "||googleadservices.com^",
    "||googlesyndication.com^",
    "||google-analytics.com^",
    "||facebook.com/tr^",
    "||amazon-adsystem.com^",
    "||adservice.google^",
    "||adsafeprotected.com^",
    "||advertising.com^",
    "||adnxs.com^",
    "||adform.net^",
    "/ads/",
    "/advertisement",
    "/banner",
    "/popup",
];

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub(super) struct Config {
    pub enabled: bool,
    pub rules: Vec<String>,
    pub allow: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            rules: DEFAULT_RULES
                .iter()
                .map(|rule| (*rule).to_owned())
                .collect(),
            allow: vec![],
        }
    }
}

pub(super) struct Filter {
    enabled: bool,
    block: Vec<Regex>,
    allow: Vec<Regex>,
}

impl Filter {
    pub fn new(config: &Config) -> Self {
        let compile =
            |rules: &[String]| rules.iter().filter_map(|rule| compile_rule(rule)).collect();
        Self {
            enabled: config.enabled,
            block: compile(&config.rules),
            allow: compile(&config.allow),
        }
    }

    fn blocks(&self, uri: &str) -> bool {
        self.enabled
            && self.block.iter().any(|rule| rule.is_match(uri))
            && !self.allow.iter().any(|rule| rule.is_match(uri))
    }
}

fn regex_rule(rule: &str) -> Option<&str> {
    let inner = rule.strip_prefix('/')?.strip_suffix('/')?;
    inner
        .contains([
            '\\', '^', '$', '*', '+', '?', '(', ')', '[', ']', '{', '}', '|', '.',
        ])
        .then_some(inner)
}

fn compile_rule(rule: &str) -> Option<Regex> {
    let rule = rule.trim();
    if rule.is_empty() || rule.starts_with('!') {
        return None;
    }
    let rule = match (regex_rule(rule), rule.split_once('$')) {
        (None, Some((pattern, _))) if !pattern.is_empty() => pattern,
        _ => rule,
    };
    if let Some(pattern) = regex_rule(rule) {
        return RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .ok();
    }
    let (anchor, rule) = if let Some(rest) = rule.strip_prefix("||") {
        (r"^[a-z][a-z0-9+.-]*://([^/?#]*\.)?", rest)
    } else if let Some(rest) = rule.strip_prefix('|') {
        ("^", rest)
    } else {
        ("", rule)
    };
    let (rule, anchor_end) = rule
        .strip_suffix('|')
        .map_or((rule, false), |body| (body, true));
    if rule.is_empty() {
        return None;
    }
    let mut pattern = anchor.to_owned();
    for ch in rule.chars() {
        match ch {
            '*' => pattern.push_str(".*"),
            '^' => pattern.push_str(r"(?:[^\w.%-]|$)"),
            _ => pattern.push_str(&regex::escape(ch.encode_utf8(&mut [0; 4]))),
        }
    }
    if anchor_end {
        pattern.push('$');
    }
    RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .ok()
}

const HTTP_URLS: PCWSTR = w!("http*://*");
const WEB_RESOURCE: COREWEBVIEW2_WEB_RESOURCE_CONTEXT = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
const DOCUMENT: COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS =
    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_DOCUMENT;

pub(super) unsafe fn set_enabled(view: &ICoreWebView2, enabled: bool) -> Result<()> {
    match (view.cast::<ICoreWebView2_22>(), enabled) {
        (Ok(view), true) => view.AddWebResourceRequestedFilterWithRequestSourceKinds(
            HTTP_URLS,
            WEB_RESOURCE,
            DOCUMENT,
        ),
        (Ok(view), false) => view.RemoveWebResourceRequestedFilterWithRequestSourceKinds(
            HTTP_URLS,
            WEB_RESOURCE,
            DOCUMENT,
        ),
        (Err(_), true) => view.AddWebResourceRequestedFilter(HTTP_URLS, WEB_RESOURCE),
        (Err(_), false) => view.RemoveWebResourceRequestedFilter(HTTP_URLS, WEB_RESOURCE),
    }
}

pub(super) unsafe fn attach(view: &ICoreWebView2, filter: Rc<RefCell<Filter>>) -> Result<()> {
    let enabled = filter.borrow().enabled;
    let environment = view.cast::<ICoreWebView2_2>()?.Environment()?;
    view.add_WebResourceRequested(
        &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.Request()?.Uri(&mut uri)?;
            if filter
                .borrow()
                .blocks(&CoTaskMemPWSTR::from(uri).to_string())
            {
                let response = environment.CreateWebResourceResponse(
                    None::<&IStream>,
                    204,
                    w!("No Content"),
                    w!(""),
                )?;
                args.SetResponse(&response)?;
            }
            Ok(())
        })),
        &mut 0,
    )?;
    if enabled {
        set_enabled(view, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_anchors_literals_regex_and_options_follow_csharp() {
        let filter = Filter::new(&Config {
            enabled: true,
            rules: [
                "||ads.example^",
                "|http://only.example/one|",
                "/ads/",
                "/pixel[0-9]+/",
                "/track*count^$script",
                "! comment",
                "/invalid[regex/",
            ]
            .map(str::to_owned)
            .to_vec(),
            allow: vec![],
        });
        for uri in [
            "https://a.ads.example:8443/asset.js",
            "https://ADS.EXAMPLE/p",
            "http://only.example/one",
            "https://news.example/ADS/render",
            "https://news.example/api/pixel42.png",
            "https://news.example/track/v1/count?q=ok",
        ] {
            assert!(filter.blocks(uri), "{uri}");
        }
        for uri in [
            "https://notads.example/",
            "https://ads.example.org/",
            "https://news.example/?location=https://ads.example/path",
            "https://only.example/one",
            "http://only.example/one?q=0",
            "https://news.example/uploads/file.png",
            "https://news.example/track/v1/countdown",
        ] {
            assert!(!filter.blocks(uri), "{uri}");
        }
    }

    #[test]
    fn disabled_by_default_and_allow_rules_take_precedence() {
        let mut config = Config::default();
        let ad = "https://example.test/ads/site.js";
        assert!(!Filter::new(&config).blocks(ad));
        config.enabled = true;
        assert!(Filter::new(&config).blocks(ad));
        config.allow.push("||example.test/ads/".into());
        assert!(!Filter::new(&config).blocks(ad));
    }
}
