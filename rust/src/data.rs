use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn is_http_url(value: &str) -> bool {
    if value.chars().any(char::is_control) || value.trim() != value {
        return false;
    }
    url::Url::parse(value)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
}

pub(crate) fn read_json<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(data) => parse_json(&data),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(err),
    }
}

pub(crate) fn parse_json<T: DeserializeOwned>(data: &[u8]) -> io::Result<T> {
    serde_json::from_slice(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub(crate) fn write_json<T: Serialize + ?Sized>(path: &Path, data: &T) -> io::Result<()> {
    with_lock(path, || {
        write_atomic(path, &serde_json::to_vec_pretty(data)?)
    })
}

pub(crate) fn create_json_if_missing<T: Serialize>(path: &Path, data: &T) -> io::Result<()> {
    with_lock(path, || {
        if !path.try_exists()? {
            write_atomic(path, &serde_json::to_vec_pretty(data)?)?;
        }
        Ok(())
    })
}

pub(crate) fn update_json<T, R>(
    path: &Path,
    update: impl FnOnce(&mut T) -> io::Result<R>,
) -> io::Result<R>
where
    T: DeserializeOwned + Serialize + Default,
{
    with_lock(path, || {
        let mut data = read_json(path)?;
        let result = update(&mut data)?;
        write_atomic(path, &serde_json::to_vec_pretty(&data)?)?;
        Ok(result)
    })
}

pub(crate) fn with_lock<T>(
    path: &Path,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension(format!(
        "{}.lock",
        path.extension()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("data")
    ));
    let deadline = Instant::now() + Duration::from_secs(3);
    let _lock = loop {
        match OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&lock_path)
        {
            Ok(lock) => break lock,
            Err(err)
                if matches!(err.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => return Err(err),
        }
    };
    operation()
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_updates_keep_every_write_and_invalid_json_is_preserved() {
        let path = std::env::temp_dir()
            .join(format!("traychrome-json-test-{}", std::process::id()))
            .join("history.json");
        thread::scope(|scope| {
            for value in 0..6 {
                let path = &path;
                scope.spawn(move || {
                    update_json::<Vec<usize>, _>(path, |rows| {
                        rows.push(value);
                        Ok(())
                    })
                    .unwrap()
                });
            }
        });
        let mut result: Vec<usize> = read_json(&path).unwrap();
        result.sort_unstable();
        assert_eq!(result, (0..6).collect::<Vec<_>>());
        fs::write(&path, b"invalid").unwrap();
        assert!(update_json::<Vec<usize>, _>(&path, |_| Ok(())).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
        fs::remove_file(&path).unwrap();
        fs::remove_file(path.with_extension("json.lock")).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
