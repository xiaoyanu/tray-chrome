use crate::{data, diagnostics, show_tray_notification};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{mpsc, Mutex, OnceLock},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Shell::NIIF_WARNING,
        WindowsAndMessaging::{PostMessageW, WM_APP},
    },
};

pub(super) const WRITE_FAILED: u32 = WM_APP + 26;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Visit {
    visited_at: DateTime<Utc>,
    title: String,
    url: String,
}

fn retain_recent(rows: &mut Vec<Visit>, now: DateTime<Utc>) -> bool {
    let len = rows.len();
    rows.retain(|row| row.visited_at >= now - TimeDelta::days(7));
    rows.len() != len
}

type Pending = (usize, PathBuf, Visit);
static WRITES: OnceLock<io::Result<mpsc::SyncSender<Pending>>> = OnceLock::new();
static FAILURE: Mutex<Option<(String, usize)>> = Mutex::new(None);

pub(super) fn record(hwnd: HWND, root: &Path, url: String, title: String) {
    if !data::is_http_url(&url)
        || url::Url::parse(&url).is_ok_and(|url| url.host_str() == Some("traychrome.invalid"))
    {
        return;
    }
    let sender = WRITES.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Pending>(256);
        std::thread::Builder::new()
            .name("history-writes".into())
            .spawn(move || {
                while let Ok((hwnd, path, row)) = rx.recv() {
                    if let Err(error) = write_visit(&path, row) {
                        report_failure(HWND(hwnd as *mut _), error.to_string());
                    }
                }
            })
            .map(|_| tx)
    });
    let sender = match sender {
        Ok(sender) => sender,
        Err(error) => {
            report_failure(hwnd, format!("无法启动历史记录写入线程：{error}"));
            return;
        }
    };
    let row = Visit {
        visited_at: Utc::now(),
        title: if title.trim().is_empty() {
            url.clone()
        } else {
            title
        },
        url,
    };
    if let Err(error) = sender.try_send((hwnd.0 as usize, root.join("history.json"), row)) {
        let detail = match error {
            mpsc::TrySendError::Full(_) => "历史记录写入队列已满",
            mpsc::TrySendError::Disconnected(_) => "历史记录写入线程已停止",
        };
        report_failure(hwnd, detail.to_owned());
    }
}

fn report_failure(hwnd: HWND, message: String) {
    let count = {
        let mut pending = FAILURE.lock().expect("history failure mailbox");
        let count = pending.take().map_or(1, |(_, count)| count + 1);
        *pending = Some((message, count));
        count
    };
    if count == 1
        && unsafe { PostMessageW(Some(hwnd), WRITE_FAILED, WPARAM(0), LPARAM(0)) }.is_err()
    {
        if let Some((message, count)) = FAILURE.lock().expect("history failure mailbox").take() {
            diagnostics::write(format_args!(
                "Recording visit history failed ({count}): {message}"
            ));
        }
    }
}

pub(super) unsafe fn dispatch_failure(hwnd: HWND) {
    let failure = FAILURE.lock().expect("history failure mailbox").take();
    if let Some((message, count)) = failure {
        let accepted = show_tray_notification(hwnd, "历史记录保存失败", &message, NIIF_WARNING);
        diagnostics::write(format_args!(
            "Recording visit history failed ({count}): {message}; tray notification accepted: {accepted}"
        ));
    }
}

fn write_visit(path: &Path, row: Visit) -> io::Result<()> {
    data::update_json::<Vec<Visit>, _>(path, |records| {
        let cutoff: Option<DateTime<Utc>> = data::read_json(&path.with_extension("cleared.json"))?;
        if cutoff.is_none_or(|cutoff| cutoff < row.visited_at) {
            retain_recent(records, Utc::now());
            records.push(row);
        }
        Ok(())
    })
}

pub(super) fn handle(root: &Path, op: &str, _args: &Value) -> io::Result<Value> {
    let path = root.join("history.json");
    match op {
        "list" => {
            let mut records: Vec<Visit> = data::read_json(&path)?;
            let now = Utc::now();
            if retain_recent(&mut records, now) {
                records = data::update_json::<Vec<Visit>, _>(&path, |fresh| {
                    retain_recent(fresh, now);
                    Ok(fresh.clone())
                })?;
            }
            records.sort_by_key(|row| std::cmp::Reverse(row.visited_at));
            Ok(serde_json::to_value(records)?)
        }
        "clear" => data::update_json::<Vec<Visit>, _>(&path, |records| {
            data::write_json(&path.with_extension("cleared.json"), &Utc::now())?;
            records.clear();
            Ok(json!(true))
        }),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "未知的历史记录操作",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_existing_csharp_dates_and_keeps_only_seven_days() {
        let input = r#"[{"VisitedAt":"2026-12-03T14:32:10.019+08:00","Url":"https://example.test/","Title":"新页面"},{"VisitedAt":"2026-11-26T12:20:04+08:00","Url":"https://example.test/old","Title":"旧页面"}]"#;
        let mut visits: Vec<Visit> = serde_json::from_str(input).unwrap();
        let now = "2026-12-04T00:00:00Z".parse().unwrap();
        assert!(retain_recent(&mut visits, now));
        assert_eq!(visits.len(), 1);
        assert_eq!(
            visits[0].visited_at.to_rfc3339(),
            "2026-12-03T06:32:10.019+00:00"
        );
    }
}
