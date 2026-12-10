use super::*;
use std::{
    fs::{self, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Component, Path, Prefix},
    process::Command,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Storage::FileSystem::{
        FileDispositionInfoEx, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX,
        FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    },
    System::Threading::{OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_SYNCHRONIZE},
    UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
        FOLDERID_ProgramFilesX86, FOLDERID_UserProfiles, FOLDERID_Windows, SHGetKnownFolderPath,
        KNOWN_FOLDER_FLAG,
    },
};

pub(super) const EXIT_FOR_WIPE: u32 = WM_APP + 48;

fn folded(path: &Path) -> PathBuf {
    PathBuf::from(path.as_os_str().to_string_lossy().to_lowercase())
}

fn safe_path(root: &Path, exe_dir: &Path, profile: &Path, system: &[PathBuf]) -> bool {
    let local = matches!(
        root.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    let root = folded(root);
    local
        && root.parent().is_some()
        && !folded(exe_dir).starts_with(&root)
        && !folded(profile).starts_with(&root)
        && !system.iter().any(|dir| {
            let dir = folded(dir);
            dir.starts_with(&root) || root.starts_with(&dir)
        })
}

fn known_folder(id: &windows::core::GUID) -> io::Result<PathBuf> {
    unsafe {
        let value =
            SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).map_err(io::Error::other)?;
        let text = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        fs::canonicalize(PathBuf::from(text.map_err(io::Error::other)?))
    }
}

fn coordinator_directory() -> io::Result<PathBuf> {
    let directory = known_folder(&FOLDERID_LocalAppData)?.join("TrayChromePrivacy");
    match fs::symlink_metadata(&directory) {
        Ok(info) if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => {
            Err(preferences::invalid("隐私清理状态目录不能是链接或联接点"))
        }
        Ok(_) => Ok(directory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(directory),
        Err(error) => Err(error),
    }
}

pub(super) fn validate(root: &Path) -> io::Result<PathBuf> {
    let rejected = || preferences::invalid("此数据路径不安全，无法启用或执行抹除模式");
    if fs::symlink_metadata(root)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(rejected());
    }
    let root = fs::canonicalize(root)?;
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    let profile = known_folder(&FOLDERID_Profile)?;
    let profiles = known_folder(&FOLDERID_UserProfiles)?;
    let mut system = vec![
        known_folder(&FOLDERID_Windows)?,
        known_folder(&FOLDERID_ProgramFiles)?,
        known_folder(&FOLDERID_ProgramData)?,
        coordinator_directory()?,
    ];
    if let Ok(dir) = known_folder(&FOLDERID_ProgramFilesX86) {
        system.push(dir);
    }
    let other_profile = folded(&root).parent() == Some(folded(&profiles).as_path());
    if other_profile || !safe_path(&root, exe.parent().ok_or_else(rejected)?, &profile, &system) {
        return Err(rejected());
    }
    Ok(root)
}

pub(super) struct Coordinator {
    root: PathBuf,
    base: PathBuf,
}

impl Coordinator {
    pub(super) fn new(root: &Path) -> io::Result<Self> {
        let root = fs::canonicalize(root)?;
        let mut hash = DefaultHasher::new();
        folded(&root).hash(&mut hash);
        let directory = coordinator_directory()?;
        fs::create_dir_all(&directory)?;
        let base = directory.join(format!("{:016x}", hash.finish()));
        Ok(Self { root, base })
    }

    pub(super) fn session(&self) -> io::Result<File> {
        let path = self.base.with_extension("lease");
        if !path.try_exists()? {
            let _ = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .or_else(|error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        File::open(&path)
                    } else {
                        Err(error)
                    }
                })?;
        }
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(path)
    }

    fn marker(&self) -> PathBuf {
        self.base.with_extension("wipe")
    }

    pub(super) fn pending(&self) -> io::Result<bool> {
        match fs::read(self.marker()) {
            Ok(bytes) if data::parse_json::<PathBuf>(&bytes)? == self.root => Ok(true),
            Ok(_) => Err(preferences::invalid("隐私清理状态与数据目录不匹配")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn report(&self, error: &io::Error) {
        let _ = fs::write(
            self.base.with_extension("log"),
            format!("{}: {error}\n", self.root.display()),
        );
    }
}

pub(super) fn spawn(root: &Path) -> io::Result<std::process::Child> {
    validate(root)?;
    Command::new(std::env::current_exe()?)
        .arg("--wipe-data")
        .arg(root)
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
}

pub(super) fn helper(root: &Path) -> io::Result<()> {
    let root = validate(root)?;
    let coordinator = Coordinator::new(&root)?;
    let result = cleanup(&coordinator);
    if let Err(error) = &result {
        coordinator.report(error);
    }
    result
}

fn cleanup(coordinator: &Coordinator) -> io::Result<()> {
    let root = &coordinator.root;
    let pending = || Ok::<_, io::Error>(coordinator.pending()? || privacy::wipe_requested(root)?);
    if !pending()? {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut processes = Vec::<(u32, File)>::new();
    let _exclusive = loop {
        if !pending()? {
            return Ok(());
        }
        for pid in instances::request_wipe_exit(root)? {
            if !processes.iter().any(|(seen, _)| *seen == pid) {
                use std::os::windows::io::FromRawHandle;
                if let Ok(process) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
                    processes.push((pid, unsafe { File::from_raw_handle(process.0) }));
                }
            }
        }
        match OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(coordinator.base.with_extension("lease"))
        {
            Ok(file) => break file,
            Err(error)
                if matches!(error.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(250));
            }
            Err(error) => return Err(error),
        }
    };
    if !pending()? {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    for (_, process) in processes {
        let delay = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u32;
        if unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), delay) } != WAIT_OBJECT_0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "TrayChrome 或 WebView2 进程未及时退出",
            ));
        }
    }
    let _root_guard = open_entry(root, false)?;
    if validate(root)? != *root {
        return Err(preferences::invalid("数据路径已变更"));
    }
    // Outside the data directory so recovery still works after deleting preferences and attempts.
    data::write_json(&coordinator.marker(), &root)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let result = empty(root);
        match result {
            Ok(()) => break,
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(250)),
        }
    }
    fs::remove_file(coordinator.marker())?;
    let _ = fs::remove_file(coordinator.base.with_extension("log"));
    Ok(())
}

fn open_entry(path: &Path, delete: bool) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | if delete { DELETE.0 } else { 0 })
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)
}

fn empty(root: &Path) -> io::Result<()> {
    let mut failures = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if let Err(error) = delete_entry(&path) {
            failures.push(format!("{}: {error}", path.display()));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(failures.join("\n")))
    }
}

fn delete_entry(path: &Path) -> io::Result<()> {
    // Retain parent handles without delete sharing while traversing and never open reparse targets.
    let entry = open_entry(path, true)?;
    let metadata = entry.metadata()?;
    if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
        empty(path)?;
    }
    let flags = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
            FILE_DISPOSITION_FLAG_DELETE.0
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
        ),
    };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(entry.as_raw_handle()),
            FileDispositionInfoEx,
            (&flags as *const FILE_DISPOSITION_INFO_EX).cast(),
            std::mem::size_of_val(&flags) as u32,
        )
    }
    .map_err(io::Error::other)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_protected_directories_and_allows_dedicated_child() {
        let exe = Path::new(r"C:\Apps\TrayChrome");
        let profile = Path::new(r"C:\Users\test");
        let system = [
            PathBuf::from(r"C:\Windows"),
            PathBuf::from(r"C:\Program Files"),
        ];
        for root in [
            r"C:\",
            r"C:\APPS",
            r"C:\Apps\TrayChrome",
            r"C:\Users",
            r"C:\Users\Test",
            r"C:\Windows\Temp",
            r"C:\Program Files\test",
            r"\\server\share",
        ] {
            assert!(!safe_path(Path::new(root), exe, profile, &system), "{root}");
        }
        assert!(safe_path(
            Path::new(r"C:\Apps\TrayChrome\data"),
            exe,
            profile,
            &system
        ));
        assert!(safe_path(
            Path::new(r"C:\Users\test\TrayChrome\data"),
            exe,
            profile,
            &system
        ));
    }
}
