use chrono::Local;
use std::{
    fmt::Arguments,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

static LOG_FILE: OnceLock<PathBuf> = OnceLock::new();

pub(super) fn start(root: &Path) {
    let file = format!(
        "TrayChrome-{}-{}.log",
        Local::now().format("%Y%m%d"),
        std::process::id()
    );
    let _ = LOG_FILE.set(root.join("logs").join(file));
    write(format_args!("Startup"));
}

static DISABLED: AtomicBool = AtomicBool::new(false);

pub(super) fn stop() {
    DISABLED.store(true, Ordering::Relaxed);
}

pub(super) fn write(message: Arguments<'_>) {
    let Some(path) = LOG_FILE.get().filter(|_| !DISABLED.load(Ordering::Relaxed)) else {
        return;
    };
    let result = (|| {
        fs::create_dir_all(path.parent().expect("diagnostic log directory"))?;
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(file, "{} {message}", Local::now().to_rfc3339())
    })();
    if let Err(error) = result {
        eprintln!("Unable to write the diagnostic log: {error}");
    }
}
