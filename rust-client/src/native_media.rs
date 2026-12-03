use std::{
    io,
    path::{Path, PathBuf},
};

/// Owns only the playable files explicitly opened from this process.
#[derive(Default)]
pub struct Files {
    root: Option<PathBuf>,
    paths: Vec<PathBuf>,
    next: u64,
}
impl Files {
    pub fn allocate(&mut self, extension: &str) -> io::Result<PathBuf> {
        if !matches!(
            extension,
            "mp4" | "webm" | "mov" | "gif" | "mp3" | "ogg" | "opus" | "m4a" | "wav" | "flac"
        ) {
            return Err(io::Error::other("Этот формат нельзя открыть как медиа"));
        }
        self.paths.retain(|path| path.exists());
        if self.paths.len() >= 4 {
            if let Some(index) = self
                .paths
                .iter()
                .position(|path| std::fs::remove_file(path).is_ok())
            {
                self.paths.remove(index);
            } else {
                return Err(io::Error::other(
                    "Закрой просмотренные медиа в проигрывателе и повтори загрузку",
                ));
            }
        }
        if self.root.is_none() {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("AyuLite-media-{}-{stamp}", std::process::id()));
            std::fs::create_dir(&root)?;
            self.root = Some(root);
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Слишком много загрузок"))?;
        let path = self
            .root
            .as_ref()
            .expect("created above")
            .join(format!("media-{}.{}", self.next, extension));
        self.paths.push(path.clone());
        Ok(path)
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = std::fs::remove_file(path);
        }
        if let Some(root) = &self.root {
            let _ = std::fs::remove_dir(root);
        }
    }
}

pub fn open(path: &Path) -> io::Result<()> {
    if !path.is_file() {
        return Err(io::Error::other("Медиафайл не найден"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let verb: Vec<u16> = "open\0".encode_utf16().collect();
        // SAFETY: NUL-terminated buffers are alive; target is an explicitly downloaded media file.
        let result = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize <= 32 {
            return Err(io::Error::other(
                "Windows не нашла проигрыватель для этого формата",
            ));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    Err(io::Error::other(
        "Системный проигрыватель поддерживается в Windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_media_never_allocates_executable_or_remote_paths() {
        let mut files = Files::default();
        for invalid in [
            "exe",
            "cmd",
            "lnk",
            "../mp4",
            "mp4.exe",
            "https://example.com",
        ] {
            assert!(files.allocate(invalid).is_err());
        }
        assert!(files.root.is_none());
        let path = files.allocate("mp4").unwrap();
        std::fs::write(&path, b"synthetic").unwrap();
        let root = files.root.clone().unwrap();
        drop(files);
        assert!(!path.exists());
        assert!(!root.exists());
    }
}
