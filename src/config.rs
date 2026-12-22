// Настройки: `%APPDATA%\Kamerton\settings.txt` (переносная копия — `settings.txt` рядом с exe),
// строки `ключ=значение`. Неизвестные строки сохраняются
// как есть — их могла записать более новая версия. Без зависимостей.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::hotkeys::{Action, AppAction, Combo};
pub use crate::mark_render::IconColor;
use crate::profiles::{AppState, Memory, Profile};
use crate::rules::{AppRule, DeviceAct, Night, When};

/// Тема окна.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

/// Язык интерфейса.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LangPref {
    #[default]
    System,
    Ru,
    En,
}

/// Вид значка в трее.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrayIcon {
    /// Знак-камертон: ручки — громкость каналов.
    #[default]
    Mark,
    /// Классическая колонка с волнами.
    Speaker,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// `theme=system|light|dark`.
    pub theme: ThemePref,
    /// `lang=system|ru|en`.
    pub lang: LangPref,
    /// Анимация открытия окна: `animate=1`.
    pub animate: bool,
    /// Колесо вне открытого окна меняет громкость: `wheel_outside=1`.
    pub wheel_outside: bool,
    /// Логарифмическая (квадратичная) шкала ползунков: `log_scale=1`.
    pub log_scale: bool,
    /// Плашка громкости при изменении колесом над значком и сочетаниями: `osd=1`.
    pub osd: bool,
    /// Вид значка в трее: `tray_icon=mark|speaker`.
    pub tray_icon: TrayIcon,
    /// Цвет значка в трее: `tray_color=purple|azure`.
    pub tray_color: IconColor,
    /// Скрытые программы: строки `hide_app=<путь exe>`.
    pub hidden_apps: BTreeSet<String>,
    /// Скрытые устройства: строки `hide_device=<id>`.
    pub hidden_devices: BTreeSet<String>,
    /// Место и размер окна микшера, физические пиксели: `mixer_rect=x,y,w,h`.
    pub mixer_rect: Option<[i32; 4]>,
    /// Окно развёрнуто: все устройства вывода и записи, а не только устройство по умолчанию.
    pub expanded: bool,
    /// Общие сочетания: `hotkey.<действие>=<сочетание>`.
    pub hotkeys: BTreeMap<Action, Combo>,
    /// Сочетания на программу: `apphotkey.<действие>.<путь exe в нижнем регистре>=<сочетание>`.
    pub app_hotkeys: BTreeMap<(AppAction, String), Combo>,
    /// Явно добавленные карточки остаются и без назначенных сочетаний.
    pub hotkey_apps: BTreeSet<String>,
    /// Сочетание на устройство — сделать его основным: `devhotkey.<id устройства>=<сочетание>`.
    pub device_hotkeys: BTreeMap<String, Combo>,
    /// Громкость устройства вывода с клавиатуры: `devvolkey.<louder|quieter|mute>.<id устройства>=<сочетание>`.
    pub device_vol_hotkeys: BTreeMap<(AppAction, String), Combo>,
    /// Потолок громкости устройства вывода по умолчанию, проценты 1..99: `limit_device=80`.
    pub limit_device: Option<u8>,
    /// Потолки программ, проценты 1..99: `limit_app.<путь exe в нижнем регистре>=60`.
    pub limit_apps: BTreeMap<String, u8>,
    /// Ночью тише: `night=1`, часы `night_from=23:00`, `night_to=07:00` и потолок `night_limit=40` на это время.
    pub night: bool,
    pub night_from: u16,
    pub night_to: u16,
    pub night_limit: u8,
    /// Окно микшера поверх всех окон: `mixer_on_top=1`.
    pub mixer_on_top: bool,
    /// Автоприглушение: `duck=1`.
    pub duck: bool,
    /// До какой доли своей громкости приглушать остальные, проценты 5..95: `duck_level=30`.
    pub duck_level: u8,
    /// Главные программы приглушения: строки `duck_app=<путь exe>`.
    pub duck_apps: BTreeSet<String>,
    /// Правила по программам: `rule.<N>.app|when|device|volume|muted=…`.
    pub rules: Vec<AppRule>,
    /// Запоминать громкость программ: `remember=1`.
    pub remember: bool,
    /// Громкость новых программ, проценты: `newapp_volume=50`; нет строки — выключено.
    pub new_app_volume: Option<u8>,
    /// Память громкости: строки `appvol=<exe>|<проценты>|<0|1>`.
    pub memory: Memory,
    /// Устройство, за которым владелец закрепил программу: строки `approute=<exe>|<id устройства>`.
    /// Windows держит закрепление за процессом, а не за программой, — после перезапуска программы
    /// Kamerton ставит его заново.
    pub app_routes: BTreeMap<String, String>,
    pub input_routes: BTreeMap<String, String>,
    /// Профили: `profile.<N>.name|output|input|on_connect=…`, `profile.<N>.app=<exe>|<проценты>|<0|1>|<устройство или ->`.
    pub profiles: Vec<Profile>,
    /// Проверять обновления при запуске и раз в сутки: `updates=1`.
    pub check_updates: bool,
    /// Предлагать пред-выпуски: `prerelease=1`.
    pub prerelease: bool,
    /// Пропущенная версия: `skip_version=1.2.3`.
    pub skip_version: Option<String>,
    /// Строки, которых эта версия не знает.
    other: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::System,
            lang: LangPref::System,
            animate: true,
            wheel_outside: false,
            log_scale: false,
            osd: true,
            tray_icon: TrayIcon::Mark,
            tray_color: IconColor::Purple,
            hidden_apps: BTreeSet::new(),
            hidden_devices: BTreeSet::new(),
            mixer_rect: None,
            expanded: false,
            hotkeys: BTreeMap::new(),
            app_hotkeys: BTreeMap::new(),
            hotkey_apps: BTreeSet::new(),
            device_hotkeys: BTreeMap::new(),
            device_vol_hotkeys: BTreeMap::new(),
            limit_device: None,
            limit_apps: BTreeMap::new(),
            night: false,
            night_from: 23 * 60,
            night_to: 7 * 60,
            night_limit: 40,
            mixer_on_top: false,
            duck: false,
            duck_level: 30,
            duck_apps: BTreeSet::new(),
            rules: Vec::new(),
            remember: true,
            new_app_volume: None,
            check_updates: true,
            prerelease: false,
            skip_version: None,
            memory: Memory::new(),
            app_routes: BTreeMap::new(),
            input_routes: BTreeMap::new(),
            profiles: Vec::new(),
            other: Vec::new(),
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(data_dir()?.join("settings.txt"))
}

/// Папка exe, если программа переносная (рядом с exe лежит `settings.txt`).
pub fn portable_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join("settings.txt").is_file().then_some(dir)
}

/// Где лежат настройки и `crash.log`: рядом с exe у переносной копии, иначе `%APPDATA%\Kamerton`.
pub fn data_dir() -> Option<PathBuf> {
    pick_dir(portable_dir(), std::env::var_os("APPDATA").map(PathBuf::from))
}

fn pick_dir(portable: Option<PathBuf>, appdata: Option<PathBuf>) -> Option<PathBuf> {
    portable.or_else(|| appdata.map(|a| a.join("Kamerton")))
}

fn percent(v: &str) -> Option<f32> {
    v.trim().parse::<u8>().ok().filter(|p| *p <= 100).map(|p| p as f32 / 100.0)
}

/// Потолок: проценты 1..99 (100 — то же, что «нет», 0 — тишина, а не потолок).
fn cap(v: &str) -> Option<u8> {
    v.trim().parse::<u8>().ok().filter(|p| (1..=99).contains(p))
}

fn pct(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 100.0).round() as u32
}

fn opt(v: &str) -> Option<String> {
    let v = v.trim();
    (!v.is_empty() && v != "-").then(|| v.to_string())
}

impl Settings {
    pub fn remove_hotkey_app(&mut self, exe: &str) {
        self.hotkey_apps.remove(exe);
        self.app_hotkeys.retain(|(_, app), _| app != exe);
    }

    /// Ночной режим, если включён.
    pub fn night(&self) -> Option<Night> {
        self.night.then_some(Night { from: self.night_from, to: self.night_to, limit: self.night_limit })
    }

    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let mut profiles: BTreeMap<usize, Profile> = BTreeMap::new();
        let mut rules: BTreeMap<usize, AppRule> = BTreeMap::new();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else {
                if !line.trim().is_empty() {
                    s.other.push(line.to_string());
                }
                continue;
            };
            let on = v == "1" || v.eq_ignore_ascii_case("true");
            if k == "expanded" {
                s.expanded = on;
            } else if k == "theme" {
                s.theme = match v {
                    "light" => ThemePref::Light,
                    "dark" => ThemePref::Dark,
                    _ => ThemePref::System,
                };
            } else if k == "lang" {
                s.lang = match v {
                    "ru" => LangPref::Ru,
                    "en" => LangPref::En,
                    _ => LangPref::System,
                };
            } else if k == "animate" {
                s.animate = on;
            } else if k == "wheel_outside" {
                s.wheel_outside = on;
            } else if k == "log_scale" {
                s.log_scale = on;
            } else if k == "osd" {
                s.osd = on;
            } else if k == "tray_icon" {
                s.tray_icon = if v == "speaker" { TrayIcon::Speaker } else { TrayIcon::Mark };
            } else if k == "tray_color" {
                s.tray_color = if v == "azure" { IconColor::Azure } else { IconColor::Purple };
            } else if k == "hide_app" && !v.is_empty() {
                s.hidden_apps.insert(v.to_lowercase());
            } else if k == "hide_device" && !v.is_empty() {
                s.hidden_devices.insert(v.to_string());
            } else if k == "mixer_rect" {
                let n: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if let [x, y, w, h] = n[..]
                    && w > 0
                    && h > 0
                {
                    s.mixer_rect = Some([x, y, w, h]);
                }
            } else if k == "remember" {
                s.remember = v == "1" || v.eq_ignore_ascii_case("true");
            } else if k == "updates" {
                s.check_updates = v == "1" || v.eq_ignore_ascii_case("true");
            } else if k == "prerelease" {
                s.prerelease = v == "1" || v.eq_ignore_ascii_case("true");
            } else if k == "skip_version" {
                s.skip_version = opt(v);
            } else if k == "newapp_volume" {
                s.new_app_volume = v.parse::<u8>().ok().filter(|p| *p <= 100);
            } else if k == "appvol" {
                let f: Vec<&str> = v.split('|').collect();
                if let [exe, vol, muted] = f[..]
                    && let Some(vol) = percent(vol)
                    && !exe.is_empty()
                {
                    s.memory.insert(exe.to_lowercase(), (vol, muted == "1"));
                }
            } else if k == "approute" || k == "inputroute" {
                if let Some((exe, dev)) = v.split_once('|')
                    && !exe.is_empty()
                    && !dev.is_empty()
                {
                    let routes = if k == "inputroute" { &mut s.input_routes } else { &mut s.app_routes };
                    routes.insert(exe.to_lowercase(), dev.to_string());
                }
            } else if k == "limit_device" {
                s.limit_device = cap(v);
            } else if let Some(exe) = k.strip_prefix("limit_app.") {
                if let Some(c) = cap(v)
                    && !exe.is_empty()
                {
                    s.limit_apps.insert(exe.to_lowercase(), c);
                }
            } else if k == "night" {
                s.night = on;
            } else if k == "night_from" {
                s.night_from = crate::rules::parse_time(v).unwrap_or(s.night_from);
            } else if k == "night_to" {
                s.night_to = crate::rules::parse_time(v).unwrap_or(s.night_to);
            } else if k == "night_limit" {
                s.night_limit = cap(v).unwrap_or(s.night_limit);
            } else if k == "mixer_on_top" {
                s.mixer_on_top = on;
            } else if k == "duck" {
                s.duck = on;
            } else if k == "duck_level" {
                if let Ok(l) = v.parse::<u8>() {
                    s.duck_level = l.clamp(5, 95);
                }
            } else if k == "hotkey_app" && !v.is_empty() && !v.starts_with("pid:") && v != "system" {
                s.hotkey_apps.insert(v.to_lowercase());
            } else if k == "duck_app" && !v.is_empty() {
                s.duck_apps.insert(v.to_lowercase());
            } else if let Some(rest) = k.strip_prefix("rule.") {
                // Неверная строка правила — пропустить без падения.
                let Some((n, field)) = rest.split_once('.') else { continue };
                let Ok(n) = n.parse::<usize>() else { continue };
                let r = rules.entry(n).or_default();
                match field {
                    "app" => r.app = v.to_lowercase(),
                    "when" => r.when = When::from_text(v).unwrap_or_default(),
                    "device" => r.device = DeviceAct::from_text(v),
                    "volume" => r.volume = v.parse::<u8>().ok().filter(|p| *p <= 100),
                    "muted" => {
                        r.muted = match v {
                            "1" => Some(true),
                            "0" => Some(false),
                            _ => None,
                        }
                    }
                    _ => {}
                }
            } else if let Some(rest) = k.strip_prefix("profile.") {
                // Неверная строка профиля — пропустить без падения.
                let Some((n, field)) = rest.split_once('.') else { continue };
                let Ok(n) = n.parse::<usize>() else { continue };
                let p = profiles.entry(n).or_default();
                match field {
                    "name" => p.name = v.to_string(),
                    "output" => p.output = opt(v),
                    "input" => p.input = opt(v),
                    "on_connect" => p.on_connect = opt(v),
                    "app" => {
                        let f: Vec<&str> = v.split('|').collect();
                        if let [exe, vol, muted, dev] = f[..]
                            && let Some(volume) = percent(vol)
                            && !exe.is_empty()
                        {
                            p.apps
                                .insert(exe.to_lowercase(), AppState { volume, muted: muted == "1", device: opt(dev) });
                        }
                    }
                    _ => {}
                }
            } else if let Some(a) = k.strip_prefix("hotkey.") {
                if let (Some(a), Some(c)) = (Action::from_key(a), Combo::parse(v)) {
                    s.hotkeys.insert(a, c);
                }
            } else if let Some(id) = k.strip_prefix("devhotkey.") {
                if let Some(c) = Combo::parse(v)
                    && !id.is_empty()
                {
                    s.device_hotkeys.insert(id.to_string(), c);
                }
            } else if let Some(rest) = k.strip_prefix("devvolkey.") {
                if let Some((a, id)) = rest.split_once('.')
                    && let (Some(a), Some(c)) = (AppAction::from_key(a), Combo::parse(v))
                    && !id.is_empty()
                {
                    s.device_vol_hotkeys.insert((a, id.to_string()), c);
                }
            } else if let Some(rest) = k.strip_prefix("apphotkey.") {
                if let Some((a, exe)) = rest.split_once('.')
                    && let (Some(a), Some(c)) = (AppAction::from_key(a), Combo::parse(v))
                    && !exe.is_empty()
                {
                    s.app_hotkeys.insert((a, exe.to_lowercase()), c);
                }
            } else {
                s.other.push(line.to_string());
            }
        }
        s.profiles = profiles.into_values().filter(|p| !p.name.is_empty()).collect();
        s.rules = rules.into_values().filter(|r| !r.app.is_empty()).collect();
        s
    }

    pub fn format(&self) -> String {
        let b = |v: bool| if v { 1 } else { 0 };
        let mut out = format!("expanded={}\n", b(self.expanded));
        let theme = match self.theme {
            ThemePref::System => "system",
            ThemePref::Light => "light",
            ThemePref::Dark => "dark",
        };
        let lang = match self.lang {
            LangPref::System => "system",
            LangPref::Ru => "ru",
            LangPref::En => "en",
        };
        out.push_str(&format!("theme={theme}\nlang={lang}\n"));
        out.push_str(&format!(
            "animate={}\nwheel_outside={}\nlog_scale={}\nosd={}\n",
            b(self.animate),
            b(self.wheel_outside),
            b(self.log_scale),
            b(self.osd)
        ));
        let icon = match self.tray_icon {
            TrayIcon::Mark => "mark",
            TrayIcon::Speaker => "speaker",
        };
        let color = match self.tray_color {
            IconColor::Purple => "purple",
            IconColor::Azure => "azure",
        };
        out.push_str(&format!("tray_icon={icon}\ntray_color={color}\n"));
        for exe in &self.hidden_apps {
            out.push_str(&format!("hide_app={exe}\n"));
        }
        for id in &self.hidden_devices {
            out.push_str(&format!("hide_device={id}\n"));
        }
        if let Some([x, y, w, h]) = self.mixer_rect {
            out.push_str(&format!("mixer_rect={x},{y},{w},{h}\n"));
        }
        out.push_str(&format!("remember={}\n", if self.remember { 1 } else { 0 }));
        out.push_str(&format!("updates={}\n", if self.check_updates { 1 } else { 0 }));
        out.push_str(&format!("prerelease={}\n", if self.prerelease { 1 } else { 0 }));
        if let Some(v) = &self.skip_version {
            out.push_str(&format!("skip_version={v}\n"));
        }
        if let Some(v) = self.new_app_volume {
            out.push_str(&format!("newapp_volume={v}\n"));
        }
        if let Some(c) = self.limit_device {
            out.push_str(&format!("limit_device={c}\n"));
        }
        for (exe, c) in &self.limit_apps {
            out.push_str(&format!("limit_app.{exe}={c}\n"));
        }
        if self.night {
            out.push_str("night=1\n");
        }
        if self.night_from != 23 * 60 {
            out.push_str(&format!("night_from={}\n", crate::rules::time_text(self.night_from)));
        }
        if self.night_to != 7 * 60 {
            out.push_str(&format!("night_to={}\n", crate::rules::time_text(self.night_to)));
        }
        if self.night_limit != 40 {
            out.push_str(&format!("night_limit={}\n", self.night_limit));
        }
        if self.mixer_on_top {
            out.push_str("mixer_on_top=1\n");
        }
        if self.duck {
            out.push_str("duck=1\n");
        }
        if self.duck_level != 30 {
            out.push_str(&format!("duck_level={}\n", self.duck_level));
        }
        for exe in &self.duck_apps {
            out.push_str(&format!("duck_app={exe}\n"));
        }
        for (n, r) in self.rules.iter().enumerate() {
            out.push_str(&format!(
                "rule.{n}.app={}\nrule.{n}.when={}\nrule.{n}.device={}\n",
                r.app,
                r.when.to_text(),
                r.device.to_text()
            ));
            if let Some(v) = r.volume {
                out.push_str(&format!("rule.{n}.volume={v}\n"));
            }
            if let Some(m) = r.muted {
                out.push_str(&format!("rule.{n}.muted={}\n", if m { 1 } else { 0 }));
            }
        }
        for (a, c) in &self.hotkeys {
            out.push_str(&format!("hotkey.{}={}\n", a.key(), c.to_text()));
        }
        for exe in &self.hotkey_apps {
            out.push_str(&format!("hotkey_app={exe}\n"));
        }
        for ((a, exe), c) in &self.app_hotkeys {
            out.push_str(&format!("apphotkey.{}.{}={}\n", a.key(), exe, c.to_text()));
        }
        for (id, c) in &self.device_hotkeys {
            out.push_str(&format!("devhotkey.{id}={}\n", c.to_text()));
        }
        for ((a, id), c) in &self.device_vol_hotkeys {
            out.push_str(&format!(
                "devvolkey.{}.{id}={}
",
                a.key(),
                c.to_text()
            ));
        }
        for (exe, (vol, muted)) in &self.memory {
            out.push_str(&format!("appvol={}|{}|{}\n", exe, pct(*vol), if *muted { 1 } else { 0 }));
        }
        for (exe, dev) in &self.app_routes {
            out.push_str(&format!("approute={exe}|{dev}\n"));
        }
        for (exe, dev) in &self.input_routes {
            out.push_str(&format!("inputroute={exe}|{dev}\n"));
        }
        for (n, p) in self.profiles.iter().enumerate() {
            out.push_str(&format!("profile.{n}.name={}\n", p.name));
            for (field, v) in [("output", &p.output), ("input", &p.input), ("on_connect", &p.on_connect)] {
                if let Some(v) = v {
                    out.push_str(&format!("profile.{n}.{field}={v}\n"));
                }
            }
            for (exe, st) in &p.apps {
                let dev = st.device.as_deref().unwrap_or("-");
                out.push_str(&format!(
                    "profile.{n}.app={}|{}|{}|{}\n",
                    exe,
                    pct(st.volume),
                    if st.muted { 1 } else { 0 },
                    dev
                ));
            }
        }
        for l in &self.other {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// Прочитать с диска. `KAMERTON_EXPANDED=0|1` — вид окна для проверки, файл при этом не меняется.
    pub fn load() -> Settings {
        let mut s =
            path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Settings::parse(&t)).unwrap_or_default();
        if let Ok(v) = std::env::var("KAMERTON_EXPANDED") {
            s.expanded = v == "1";
        }
        s
    }

    /// Поля, которые может менять и второй процесс. Обычное сохранение
    /// (например, таймер громкости) не должно откатывать их к старой копии.
    pub fn reload_mixer(&mut self) {
        if let Some(text) = path().and_then(|p| std::fs::read_to_string(p).ok()).filter(|t| !t.is_empty()) {
            let disk = Self::parse(&text);
            self.app_routes = disk.app_routes;
            self.input_routes = disk.input_routes;
            self.hidden_apps = disk.hidden_apps;
            self.hidden_devices = disk.hidden_devices;
            self.mixer_rect = disk.mixer_rect;
        }
    }

    pub fn save(&self) {
        let mut current = self.clone();
        current.reload_mixer();
        current.save_mixer();
    }

    pub fn save_mixer(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&p, self.format()) {
            eprintln!("settings: cannot write {}: {e}", p.display());
        }
    }
}

#[cfg(test)]
mod dir_tests {
    use super::pick_dir;
    use std::path::PathBuf;

    #[test]
    fn data_dir_choice() {
        let exe = PathBuf::from(r"C:\Tools\Kamerton");
        let app = PathBuf::from(r"C:\Users\demo\AppData\Roaming");
        assert_eq!(pick_dir(Some(exe.clone()), Some(app.clone())), Some(exe));
        assert_eq!(pick_dir(None, Some(app.clone())), Some(app.join("Kamerton")));
        assert_eq!(pick_dir(None, None), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_unknown_lines() {
        let s = Settings::parse("expanded=1\nfuture=yes\n\n# note\n");
        assert!(s.expanded);
        assert_eq!(
            s.format(),
            "expanded=1\ntheme=system\nlang=system\nanimate=1\nwheel_outside=0\nlog_scale=0\nosd=1\ntray_icon=mark\ntray_color=purple\nremember=1\nupdates=1\nprerelease=0\nfuture=yes\n# note\n"
        );
        assert_eq!(Settings::parse(&s.format()), s);
    }

    #[test]
    fn device_volume_hotkeys_round_trip() {
        let s = Settings::parse(
            "devvolkey.louder.{0.0.0.00000000}.{demo-1}=Shift+VolumeUp
devvolkey.mute.{demo-1}=Ctrl+Alt+M
devvolkey.bogus.x=Ctrl+Alt+1
devvolkey.louder.=Ctrl+Alt+2
",
        );
        assert_eq!(s.device_vol_hotkeys.len(), 2);
        let key = (AppAction::Louder, "{0.0.0.00000000}.{demo-1}".to_string());
        assert_eq!(s.device_vol_hotkeys[&key].to_text(), "Shift+VolumeUp");
        let back = Settings::parse(&s.format());
        assert_eq!(back.device_vol_hotkeys, s.device_vol_hotkeys);
    }

    #[test]
    fn device_hotkeys_round_trip() {
        let s = Settings::parse(
            "devhotkey.{0.0.0.00000000}.{demo-1}=Ctrl+Alt+1\ndevhotkey.=Ctrl+Alt+2\nhotkey.prev_output=Ctrl+Alt+Left\n",
        );
        assert_eq!(s.device_hotkeys.len(), 1);
        assert_eq!(s.device_hotkeys["{0.0.0.00000000}.{demo-1}"].to_text(), "Ctrl+Alt+1");
        assert!(s.hotkeys.contains_key(&Action::PrevOutput));
        assert_eq!(Settings::parse(&s.format()), s);
    }

    #[test]
    fn update_settings_round_trip() {
        let s = Settings::parse("updates=0\nprerelease=1\nskip_version=1.2.3\n");
        assert!(!s.check_updates && s.prerelease);
        assert_eq!(s.skip_version.as_deref(), Some("1.2.3"));
        assert_eq!(Settings::parse(&s.format()), s);
        assert!(Settings::parse("").check_updates);
    }

    #[test]
    fn independent_input_output_routes() {
        let mut st = Settings::parse("approute=Player.exe|headphones\ninputroute=player.exe|mic\n");
        st = Settings::parse(&st.format());
        assert_eq!(st.input_routes.remove("player.exe").as_deref(), Some("mic"));
        assert_eq!(st.app_routes["player.exe"], "headphones");
    }

    #[test]
    fn removing_hotkey_card_preserves_other_apps_and_rules() {
        let mut s = Settings::parse(concat!(
            "hotkey_app=A.exe\nhotkey_app=b.exe\nhotkey_app=c.exe\n",
            "apphotkey.louder.a.exe=Ctrl+F7\napphotkey.mute.a.exe=Ctrl+F8\n",
            "apphotkey.mute.b.exe=Ctrl+F9\nrule.0.app=a.exe\n",
        ));
        s.remove_hotkey_app("a.exe");
        let restored = Settings::parse(&s.format());
        assert_eq!(restored.hotkey_apps, BTreeSet::from(["b.exe".into(), "c.exe".into()]));
        assert_eq!(restored.app_hotkeys.len(), 1);
        assert!(restored.app_hotkeys.contains_key(&(AppAction::Mute, "b.exe".into())));
        assert_eq!(restored.rules[0].app, "a.exe");
    }

    #[test]
    fn hotkeys_round_trip_and_bad_lines_skipped() {
        let text = concat!(
            "hotkey.louder=Ctrl+Alt+Up\n",
            "hotkey.quieter=Ctrl+Чепуха\n",
            "hotkey.nope=Ctrl+A\n",
            r"apphotkey.mute.C:\Apps\player.exe=Ctrl+Shift+F9",
            "\n",
            "apphotkey.louder.=Ctrl+B\n",
        );
        let s = Settings::parse(text);
        assert_eq!(s.hotkeys.len(), 1);
        assert_eq!(s.hotkeys[&Action::Louder].to_text(), "Ctrl+Alt+Up");
        assert_eq!(s.app_hotkeys.len(), 1);
        assert_eq!(s.app_hotkeys[&(AppAction::Mute, r"c:\apps\player.exe".to_string())].to_text(), "Ctrl+Shift+F9");
        assert_eq!(Settings::parse(&s.format()), s);
    }

    #[test]
    fn profiles_and_memory_round_trip() {
        let text = concat!(
            "remember=0\n",
            "newapp_volume=40\n",
            r"appvol=C:\Apps\Player.exe|30|1",
            "\n",
            "appvol=bad|x|0\n",
            "profile.1.name=Игра\n",
            "profile.1.output={0.0.0.00000000}.{demo-phones}\n",
            "profile.1.on_connect={0.0.0.00000000}.{demo-phones}\n",
            r"profile.1.app=c:\apps\browser.exe|20|0|{0.0.0.00000000}.{demo-phones}",
            "\n",
            r"profile.1.app=c:\apps\player.exe|70|1|-",
            "\n",
            "profile.3.output=nameless-is-dropped\n",
        );
        let s = Settings::parse(text);
        assert!(!s.remember);
        assert_eq!(s.new_app_volume, Some(40));
        assert_eq!(s.memory.len(), 1);
        assert_eq!(s.memory[r"c:\apps\player.exe"], (0.3, true));
        assert_eq!(s.profiles.len(), 1);
        let p = &s.profiles[0];
        assert_eq!(p.name, "Игра");
        assert_eq!(p.apps[r"c:\apps\browser.exe"].device.as_deref(), Some("{0.0.0.00000000}.{demo-phones}"));
        assert_eq!(p.apps[r"c:\apps\player.exe"], AppState { volume: 0.7, muted: true, device: None });
        assert_eq!(Settings::parse(&s.format()), s);
    }

    #[test]
    fn view_settings_round_trip() {
        let text = concat!(
            "theme=dark\nlang=en\nanimate=0\nwheel_outside=1\nlog_scale=1\n",
            r"hide_app=C:\Apps\Noisy.exe",
            "\nhide_device={0.0.0.00000000}.{demo}\nmixer_rect=10,20,900,500\nmixer_rect=bad\n",
        );
        let s = Settings::parse(text);
        assert_eq!((s.theme, s.lang), (ThemePref::Dark, LangPref::En));
        assert!(!s.animate && s.wheel_outside && s.log_scale);
        assert!(s.hidden_apps.contains(r"c:\apps\noisy.exe"));
        assert!(s.hidden_devices.contains("{0.0.0.00000000}.{demo}"));
        assert_eq!(s.mixer_rect, Some([10, 20, 900, 500]));
        assert_eq!(Settings::parse(&s.format()), s);
    }

    #[test]
    fn limits_duck_and_rules_round_trip() {
        let text = concat!(
            "limit_device=80\n",
            "limit_app.C:\\Apps\\Ads.exe=40\n",
            "limit_app.bad.exe=100\n",
            "limit_app.zero.exe=0\n",
            "duck=1\nduck_level=200\n",
            "duck_app=C:\\Apps\\Call.exe\n",
            "rule.0.app=C:\\Apps\\Game.exe\n",
            "rule.0.when=device:{0.0.0.00000000}.{phones}\n",
            "rule.0.device={0.0.0.00000000}.{phones}\n",
            "rule.0.volume=70\nrule.0.muted=0\n",
            "rule.1.when=running\n",
            "rule.2.app=player.exe\nrule.2.volume=300\nrule.2.muted=maybe\nrule.x.app=nope\n",
        );
        let s = Settings::parse(text);
        assert_eq!(s.limit_device, Some(80));
        assert_eq!(s.limit_apps.len(), 1);
        assert_eq!(s.limit_apps[r"c:\apps\ads.exe"], 40);
        assert!(s.duck);
        assert_eq!(s.duck_level, 95, "доля зажата в 5..95");
        assert!(s.duck_apps.contains(r"c:\apps\call.exe"));
        // Правило без программы отброшено; громкость сверх 100 и неверное «без звука» — не заданы.
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].when, When::WithDevice("{0.0.0.00000000}.{phones}".into()));
        assert_eq!(s.rules[0].device, DeviceAct::Device("{0.0.0.00000000}.{phones}".into()));
        assert_eq!((s.rules[0].volume, s.rules[0].muted), (Some(70), Some(false)));
        assert_eq!((s.rules[1].volume, s.rules[1].muted), (None, None));
        assert_eq!(Settings::parse(&s.format()), s);
        let d = Settings::parse("");
        assert!(!d.duck && d.duck_level == 30 && d.limit_device.is_none() && d.rules.is_empty());
    }

    #[test]
    fn night_and_mixer_on_top_round_trip() {
        let d = Settings::parse("");
        assert!(!d.night && d.night().is_none() && !d.mixer_on_top);
        assert_eq!((d.night_from, d.night_to, d.night_limit), (23 * 60, 7 * 60, 40));
        let s = Settings::parse("night=1\nnight_from=22:30\nnight_to=06:00\nnight_limit=25\nmixer_on_top=1\n");
        assert_eq!(s.night(), Some(Night { from: 22 * 60 + 30, to: 6 * 60, limit: 25 }));
        assert!(s.mixer_on_top);
        assert_eq!(Settings::parse(&s.format()), s);
        // Неразборчивое время и потолок — как по умолчанию.
        let bad = Settings::parse("night=1\nnight_from=25:00\nnight_to=x\nnight_limit=100\n");
        assert_eq!((bad.night_from, bad.night_to, bad.night_limit), (23 * 60, 7 * 60, 40));
    }

    #[test]
    fn osd_setting_round_trip() {
        assert!(Settings::parse("").osd);
        let s = Settings::parse("osd=0\n");
        assert!(!s.osd);
        assert_eq!(Settings::parse(&s.format()), s);
    }

    #[test]
    fn tray_icon_round_trip() {
        let s = Settings::parse("tray_icon=speaker\ntray_color=azure\n");
        assert_eq!((s.tray_icon, s.tray_color), (TrayIcon::Speaker, IconColor::Azure));
        assert_eq!(Settings::parse(&s.format()), s);
        let s = Settings::parse("tray_icon=glyph\ntray_color=green\n");
        assert_eq!((s.tray_icon, s.tray_color), (TrayIcon::Mark, IconColor::Purple));
    }

    #[test]
    fn missing_or_bad_values_are_defaults() {
        let s = Settings::parse("");
        assert!(!s.expanded && s.remember && s.new_app_volume.is_none());
        assert!(!Settings::parse("expanded=maybe").expanded);
        assert!(Settings::parse("expanded = true").expanded);
        assert_eq!(Settings::parse("newapp_volume=300").new_app_volume, None);
    }
}
