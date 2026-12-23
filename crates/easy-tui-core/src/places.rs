//! Боковая панель: стандартные каталоги, закреплённые и диски.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
    /// Свободно и всего, байт.
    pub space: Option<(u64, u64)>,
}

fn place(name: &str, path: PathBuf) -> Place {
    Place { name: name.into(), path, space: None }
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }))
}

/// `~/x` из поля ввода.
pub fn expand_home(s: &str) -> String {
    match s.strip_prefix("~/") {
        Some(r) => home().join(r).display().to_string(),
        None => s.into(),
    }
}

pub fn standard() -> Vec<Place> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    let list: [(&str, Option<PathBuf>, &str); 7] = [
        ("Downloads", dirs::download_dir(), "Downloads"),
        ("Documents", dirs::document_dir(), "Documents"),
        ("Pictures", dirs::picture_dir(), "Pictures"),
        ("Videos", dirs::video_dir(), if cfg!(target_os = "macos") { "Movies" } else { "Videos" }),
        ("Music", dirs::audio_dir(), "Music"),
        ("Templates", dirs::template_dir(), "Templates"),
        ("PublicShare", dirs::public_dir(), "Public"),
    ];
    let mut out = vec![place("Home", home.clone())];
    for (name, known, fallback) in list {
        let p = known.unwrap_or_else(|| home.join(fallback));
        // xdg-user-dirs указывает на $HOME, если каталог отключён
        if p != home && p.is_dir() {
            out.push(place(name, p));
        }
    }
    out
}

pub fn disks() -> Vec<Place> {
    let Ok(list) = sysinfo::Disks::new_with_refreshed_list() else { return vec![] };
    let mut out: Vec<Place> = Vec::new();
    for d in list.iter() {
        let mp = d.mount_point();
        let s = mp.to_string_lossy();
        let service = ["/boot", "/snap", "/var/lib", "/run/", "/proc", "/sys", "/dev", "/etc", "/System/Volumes"];
        let keep = s.starts_with("/run/media");
        // хранилища показываются отдельно, вместе с состоянием
        if crate::storage::is_remote(mp) {
            continue;
        }
        if d.total_space() == 0 || (!keep && service.iter().any(|x| s.starts_with(x))) || out.iter().any(|p| p.path == mp) {
            continue;
        }
        let name = if s == "/" {
            "/".to_string()
        } else if cfg!(windows) {
            format!("{} {}", s.trim_end_matches('\\'), d.name().to_string_lossy())
        } else {
            mp.file_name().map_or_else(|| s.to_string(), |n| n.to_string_lossy().into_owned())
        };
        out.push(Place {
            name: name.trim().into(),
            path: mp.to_path_buf(),
            space: Some((d.available_space(), d.total_space())),
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Pins {
    pub pins: Vec<PathBuf>,
}

impl Pins {
    /// Возвращает `true`, если каталог теперь закреплён.
    pub fn toggle(&mut self, p: &Path) -> bool {
        match self.pins.iter().position(|x| x == p) {
            Some(i) => {
                self.pins.remove(i);
                false
            }
            None => {
                self.pins.push(p.to_path_buf());
                true
            }
        }
    }
    pub fn shift(&mut self, i: usize, down: bool) -> usize {
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        if i < self.pins.len() && j < self.pins.len() {
            self.pins.swap(i, j);
            return j;
        }
        i
    }
}
