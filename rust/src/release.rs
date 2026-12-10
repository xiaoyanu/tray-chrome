use crate::userscripts;
use serde_json::{json, Value};
use std::{io, time::Duration};

const RELEASES_API: &str = "https://api.github.com/repos/xiaoyanu/tray-chrome/releases";
const DOWNLOAD_BASE: &str = "https://github.com/xiaoyanu/tray-chrome/releases/download";

fn version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.split('.');
    let number = |part: &str| {
        if part.is_empty()
            || !part.bytes().all(|byte| byte.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        part.parse().ok()
    };
    let result = [
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
    ];
    parts.next().is_none().then_some(result)
}

pub(super) fn asset_url(tag: &str) -> Option<String> {
    let release_version = tag.strip_prefix("rust-v").unwrap_or(tag);
    version(release_version)?;
    Some(format!(
        "{DOWNLOAD_BASE}/{tag}/TrayChrome-Rust-{release_version}-win-x64.zip"
    ))
}

fn available(releases: &[Value]) -> impl Iterator<Item = ([u64; 3], &str)> {
    releases
        .iter()
        .filter(|release| release["draft"] == false && release["prerelease"] == false)
        .filter_map(|release| {
            let tag = release["tag_name"].as_str()?;
            let release_version = tag.strip_prefix("rust-v").unwrap_or(tag);
            let number = version(release_version)?;
            let url = asset_url(tag)?;
            let has_archive = release["assets"]
                .as_array()?
                .iter()
                .any(|asset| asset["state"] == "uploaded" && asset["browser_download_url"] == url);
            has_archive.then_some((number, tag))
        })
}

pub(super) fn check() -> io::Result<Value> {
    let mut latest = None;
    for page in 1.. {
        let bytes = userscripts::download(
            &format!("{RELEASES_API}?per_page=100&page={page}"),
            12 * 1024 * 1024,
            Duration::from_secs(15),
        )?;
        let releases: Vec<Value> = serde_json::from_slice(&bytes)?;
        if let Some((number, tag)) = available(&releases)
            .filter(|(number, _)| {
                latest
                    .as_ref()
                    .is_none_or(|(previous, _)| number > previous)
            })
            .max_by_key(|(number, _)| *number)
        {
            latest = Some((number, tag.to_owned()));
        }
        if releases.len() < 100 {
            break;
        }
    }
    Ok(match latest {
        Some((number, tag)) => {
            json!({"tag":tag, "newer":Some(number) > version(env!("CARGO_PKG_VERSION"))})
        }
        None => json!({"tag":null, "newer":false}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_only_a_stable_rust_release_with_the_expected_windows_archive() {
        let fixture = |tag: &str, prerelease, draft| {
            json!({
                "tag_name": tag, "draft": draft, "prerelease": prerelease,
                "assets": [{"state":"uploaded", "browser_download_url":asset_url(tag)}],
            })
        };
        let releases = [
            fixture("v90.0.0", false, false),
            fixture("rust-v2.0.0", true, false),
            fixture("rust-v1.0.0", false, true),
            fixture("0.11.0", false, false),
            fixture("rust-v0.8.0", false, false),
            fixture("rust-v0.9.0", false, false),
            fixture("rust-v0.10.0", false, false),
        ];
        assert_eq!(available(&releases).max(), Some(([0, 11, 0], "0.11.0")));
        assert_eq!(
            asset_url("0.11.0").as_deref(),
            Some("https://github.com/xiaoyanu/tray-chrome/releases/download/0.11.0/TrayChrome-Rust-0.11.0-win-x64.zip")
        );
        assert_eq!(
            asset_url("rust-v0.10.0").as_deref(),
            Some("https://github.com/xiaoyanu/tray-chrome/releases/download/rust-v0.10.0/TrayChrome-Rust-0.10.0-win-x64.zip")
        );
        assert!(asset_url("0.10.0/other").is_none());
    }
}
