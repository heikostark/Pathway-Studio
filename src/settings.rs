//! Settings that are stored automatically in an INI file (theme, palette, routing, layout and
//! export options, recent files). Location: `$PATHWAY_STUDIO_CONFIG`, otherwise
//! `<config dir>/pathway-studio/settings.ini` (`~/.config`, `%APPDATA%` or `~/Library/Application Support`).

use std::collections::BTreeMap;
use std::path::PathBuf;

/// `section -> key -> value`, in the order of the file.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Ini {
    pub sections: BTreeMap<String, BTreeMap<String, String>>,
}

impl Ini {
    pub fn parse(text: &str) -> Ini {
        let mut ini = Ini::default();
        let mut cur = String::new();
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
                continue;
            }
            if let Some(s) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                cur = s.trim().to_string();
            } else if let Some((k, v)) = l.split_once('=') {
                ini.sections.entry(cur.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        ini
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections.get(section).and_then(|s| s.get(key)).map(String::as_str)
    }

    pub fn set(&mut self, section: &str, key: &str, value: impl ToString) {
        self.sections.entry(section.to_string()).or_default().insert(key.to_string(), value.to_string());
    }

    pub fn get_bool(&self, section: &str, key: &str, default: bool) -> bool {
        match self.get(section, key) {
            Some("true" | "1" | "yes") => true,
            Some("false" | "0" | "no") => false,
            _ => default,
        }
    }

    pub fn get_f32(&self, section: &str, key: &str, default: f32) -> f32 {
        self.get(section, key).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(default)
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from("; Pathway Studio settings – written automatically\n");
        for (name, kv) in &self.sections {
            s.push_str(&format!("\n[{name}]\n"));
            for (k, v) in kv {
                s.push_str(&format!("{k} = {v}\n"));
            }
        }
        s
    }
}

/// Where the settings file lives (`None` in tests, so that they never touch the real file).
pub fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if let Some(p) = std::env::var_os("PATHWAY_STUDIO_CONFIG").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()).map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("pathway-studio").join("settings.ini"))
}

pub fn load() -> Ini {
    path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Ini::parse(&t)).unwrap_or_default()
}

pub fn save(text: &str) {
    if let Some(p) = path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // write to a temporary file first, so a crash cannot leave a truncated settings file
        let tmp = p.with_extension("ini.tmp");
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &p).is_err() {
            let _ = std::fs::write(&p, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ini_roundtrip() {
        let mut i = Ini::default();
        i.set("appearance", "theme", "dark");
        i.set("recent", "1", "/a b/c.xml");
        i.set("map", "hide_hubs", true);
        let j = Ini::parse(&i.to_text());
        assert_eq!(i, j);
        assert_eq!(j.get("appearance", "theme"), Some("dark"));
        assert!(j.get_bool("map", "hide_hubs", false));
        assert_eq!(j.get_f32("map", "missing", 2.5), 2.5);
    }
}
