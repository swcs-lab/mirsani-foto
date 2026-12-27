//! Tiny own settings store for mirsani foto.
//! Uses a plain UTF-8 text file under %LOCALAPPDATA%; no original registry keys or
//! configuration formats are reused.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub last_file: Option<PathBuf>,
    /// Favorited image paths (case-insensitive path identity on Windows).
    favorites: Vec<PathBuf>,
}

fn settings_path() -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os("PHOTOVIEWER_SETTINGS_PATH") {
        if !override_path.is_empty() {
            return Some(PathBuf::from(override_path));
        }
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })?;
    Some(base.join("MirsaniFoto").join("settings.conf"))
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_ascii_lowercase()
}

impl Settings {
    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Settings::default();
        };
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_text(&text),
            Err(_) => Settings::default(),
        }
    }

    pub fn from_text(text: &str) -> Self {
        let mut settings = Settings::default();
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("last_file=") {
                if !value.is_empty() {
                    settings.last_file = Some(PathBuf::from(value));
                }
            } else if let Some(value) = line.strip_prefix("favorite=") {
                if !value.is_empty() {
                    let p = PathBuf::from(value);
                    if !settings.is_favorite(&p) {
                        settings.favorites.push(p);
                    }
                }
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        let mut text = String::new();
        if let Some(last) = &self.last_file {
            text.push_str("last_file=");
            text.push_str(&sanitize_line(last));
            text.push('\n');
        }
        for fav in &self.favorites {
            text.push_str("favorite=");
            text.push_str(&sanitize_line(fav));
            text.push('\n');
        }
        text
    }

    pub fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = self.to_text();
        let tmp = path.with_extension("conf.tmp");
        if std::fs::write(&tmp, text.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn remember_file(&mut self, path: &Path) {
        self.last_file = Some(path.to_path_buf());
    }

    pub fn is_favorite(&self, path: &Path) -> bool {
        let key = path_key(path);
        self.favorites.iter().any(|p| path_key(p) == key)
    }

    /// Toggle favorite state for `path` and return the new state.
    pub fn toggle_favorite(&mut self, path: &Path) -> bool {
        let key = path_key(path);
        if let Some(pos) = self.favorites.iter().position(|p| path_key(p) == key) {
            self.favorites.remove(pos);
            false
        } else {
            self.favorites.push(path.to_path_buf());
            true
        }
    }

    pub fn favorites(&self) -> &[PathBuf] {
        &self.favorites
    }
}

fn sanitize_line(path: &Path) -> String {
    path.to_string_lossy().replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_roundtrip_last_file_and_favorites() {
        let mut s = Settings::default();
        s.remember_file(Path::new(r"D:\pics\A.JPG"));
        assert!(s.toggle_favorite(Path::new(r"D:\pics\A.JPG")));
        assert!(s.toggle_favorite(Path::new(r"D:\pics\b.png")));
        assert!(!s.toggle_favorite(Path::new(r"D:\pics\a.jpg"))); // case-insensitive removal
        assert!(s.is_favorite(Path::new(r"D:\PICS\B.PNG")));
        let text = s.to_text();
        let parsed = Settings::from_text(&text);
        assert_eq!(parsed.last_file.as_deref(), Some(Path::new(r"D:\pics\A.JPG")));
        assert!(!parsed.is_favorite(Path::new(r"D:\pics\a.jpg")));
        assert!(parsed.is_favorite(Path::new(r"D:\pics\b.png")));
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut s = Settings::default();
        let p = Path::new(r"D:\x\y.jpg");
        assert!(!s.is_favorite(p));
        assert!(s.toggle_favorite(p));
        assert!(s.is_favorite(p));
        assert_eq!(s.favorites().len(), 1);
        assert!(!s.toggle_favorite(p));
        assert!(s.favorites().is_empty());
    }
}
