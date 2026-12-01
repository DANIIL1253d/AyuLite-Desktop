use crate::policy::Settings;
use crate::protect;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub struct Profile {
    pub root: PathBuf,
    pub settings: Settings,
    _lock: File,
}
impl Profile {
    pub fn open(root: &Path) -> io::Result<Self> {
        if root.components().any(|c| {
            c.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("tdata")
        }) || [
            "tdata",
            "TelegramForcePortable",
            "TelegramAlpha_data",
            "TelegramBeta_data",
        ]
        .iter()
        .any(|name| root.join(name).exists())
        {
            return Err(io::Error::other(
                "Выбери отдельную пустую папку для AyuLite Rust",
            ));
        }
        fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let marker = root.join("ayulite-rust.profile");
        if !marker.exists() && fs::read_dir(&root)?.next().is_some() {
            return Err(io::Error::other(
                "Папка содержит посторонние файлы; нужен отдельный профиль",
            ));
        }
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        #[cfg(not(windows))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows is required",
        ));
        let lock = options
            .open(root.join("profile.lock"))
            .map_err(|_| io::Error::other("Профиль уже открыт или недоступен для записи"))?;
        if !marker.exists() {
            fs::write(&marker, b"AyuLite Rust profile 1\n")?;
        }
        let settings = match File::open(root.join("settings.dat")) {
            Ok(file) => {
                let mut cipher = Vec::new();
                file.take(protect::MAX_BLOB as u64 + 1)
                    .read_to_end(&mut cipher)?;
                let plain = Zeroizing::new(protect::open(&cipher)?);
                serde_json::from_slice(&plain).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Повреждены настройки профиля; файл сохранён без изменений",
                    )
                })?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            root,
            settings,
            _lock: lock,
        })
    }
    pub fn save_settings(&self, settings: Settings) -> io::Result<()> {
        let plain = Zeroizing::new(serde_json::to_vec(&settings).map_err(io::Error::other)?);
        protect::store(&self.root.join("settings.dat"), &plain)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    fn folder() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ayulite-profile-fixture-{}-{suffix}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        root
    }
    #[test]
    fn own_profile_has_an_exclusive_lock_and_persistent_settings() {
        let root = folder();
        let profile = Profile::open(&root).unwrap();
        assert!(Profile::open(&root).is_err());
        profile
            .save_settings(Settings {
                ghost: false,
                ..Settings::default()
            })
            .unwrap();
        drop(profile);
        assert!(!Profile::open(&root).unwrap().settings.ghost);
    }
    #[test]
    fn refuses_foreign_folders_and_preserves_corrupt_settings() {
        let foreign = folder();
        fs::create_dir(foreign.join("tdata")).unwrap();
        assert!(Profile::open(&foreign).is_err());
        assert!(!foreign.join("profile.lock").exists());
        let root = folder();
        drop(Profile::open(&root).unwrap());
        let file = root.join("settings.dat");
        fs::write(&file, b"public corrupt fixture").unwrap();
        assert!(Profile::open(&root).is_err());
        assert_eq!(fs::read(file).unwrap(), b"public corrupt fixture");
    }
}
