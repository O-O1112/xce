use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    ZhTw,
    En,
}

impl Lang {
    pub fn t<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::ZhTw => zh,
            Lang::En => en,
        }
    }

    pub fn toggle(&mut self) {
        *self = match *self {
            Lang::ZhTw => Lang::En,
            Lang::En => Lang::ZhTw,
        };
        self.save();
    }

    pub fn load() -> Self {
        let Some(p) = pref_path() else {
            return Lang::ZhTw;
        };
        match std::fs::read_to_string(p).ok().as_deref().map(str::trim) {
            Some("en") => Lang::En,
            _ => Lang::ZhTw,
        }
    }

    pub fn save(self) {
        if let Some(p) = pref_path() {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let code = if self == Lang::En { "en" } else { "zh-TW" };
            let _ = std::fs::write(p, code);
        }
    }
}

fn pref_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("xce").join("lang.txt"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".config").join("xce").join("lang.txt"))
    }
}
