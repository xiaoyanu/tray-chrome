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
    version(tag)?;
    Some(format!(
        "{DOWNLOAD_BASE}/rust-v{tag}/TrayChrome-Rust-{tag}-win-x64.zip"
    ))
}

fn available(releases: &[Value]) -> impl Iterator<Item = ([u64; 3], &str)> {
    releases
        .iter()
        .filter(|release| release["draft"] == false && release["prerelease"] == false)
        .filter_map(|release| {
            let tag = release["tag_name"].as_str()?.strip_prefix("rust-v")?;
            let url = asset_url(tag)?;
            let has_archive = release["assets"]
                .as_array()?
                .iter()
                .any(|asset| asset["state"] == "uploaded" && asset["browser_download_url"] == url);
            has_archive.then(|| (version(tag).expect("asset URL requires a version"), tag))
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
        let fixture = |tag: &str, version, prerelease, draft| {
            json!({
                "tag_name": tag, "draft": draft, "prerelease": prerelease,
                "assets": [{"state":"uploaded", "browser_download_url":asset_url(version)}],
            })
        };
        let releases = [
            fixture("v90.0.0", "90.0.0", false, false),
            fixture("rust-v2.0.0", "2.0.0", true, false),
            fixture("rust-v1.0.0", "1.0.0", false, true),
            fixture("rust-v0.11.0", "0.11.1", false, false),
            fixture("rust-v0.9.0", "0.9.0", false, false),
            fixture("rust-v0.10.0", "0.10.0", false, false),
        ];
        assert_eq!(available(&releases).max(), Some(([0, 10, 0], "0.10.0")));
        assert!(asset_url("0.10.0/other").is_none());
    }
}
