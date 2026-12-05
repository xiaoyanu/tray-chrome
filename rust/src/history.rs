use crate::data;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{mpsc, OnceLock},
};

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

type Pending = (PathBuf, Visit);
static WRITES: OnceLock<Option<mpsc::SyncSender<Pending>>> = OnceLock::new();

pub(super) fn record(root: &Path, url: String, title: String) {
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
                while let Ok((path, row)) = rx.recv() {
                    let _ = write_visit(&path, row);
                }
            })
            .ok()
            .map(|_| tx)
    });
    if let Some(sender) = sender {
        let title = if title.trim().is_empty() {
            url.clone()
        } else {
            title
        };
        let row = Visit {
            visited_at: Utc::now(),
            title,
            url,
        };
        let _ = sender.try_send((root.join("history.json"), row));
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
