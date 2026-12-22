// Горячие клавиши: сочетание ↔ текст (`Ctrl+Alt+Up`) ↔ (модификаторы, код клавиши Windows), действия.
// Регистрирует их поток трея (`tray.rs`), записывает страница настроек окна (`flyout.rs`).

use crate::config::Settings;

/// Клавиша сочетания. Имена для `settings.txt` и показа — те же, что давал egui (`Key::name`):
/// стрелки словами, буквы и цифры одним знаком, пунктуация самим знаком.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Letter(char),
    Digit(u32),
    F(u8),
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    Space,
    Enter,
    Tab,
    Escape,
    Backspace,
    Minus,
    Equals,
    Comma,
    Period,
    Semicolon,
    Slash,
    Backslash,
    OpenBracket,
    CloseBracket,
    Quote,
    Backtick,
}

impl Key {
    pub fn name(self) -> String {
        match self {
            Key::Letter(c) => c.to_string(),
            Key::Digit(n) => n.to_string(),
            Key::F(n) => format!("F{n}"),
            Key::ArrowUp => "Up".into(),
            Key::ArrowDown => "Down".into(),
            Key::ArrowLeft => "Left".into(),
            Key::ArrowRight => "Right".into(),
            Key::PageUp => "PageUp".into(),
            Key::PageDown => "PageDown".into(),
            Key::Home => "Home".into(),
            Key::End => "End".into(),
            Key::Insert => "Insert".into(),
            Key::Delete => "Delete".into(),
            Key::Space => "Space".into(),
            Key::Enter => "Enter".into(),
            Key::Tab => "Tab".into(),
            Key::Escape => "Escape".into(),
            Key::Backspace => "Backspace".into(),
            Key::Minus => "-".into(),
            Key::Equals => "=".into(),
            Key::Comma => ",".into(),
            Key::Period => ".".into(),
            Key::Semicolon => ";".into(),
            Key::Slash => "/".into(),
            Key::Backslash => "\\".into(),
            Key::OpenBracket => "[".into(),
            Key::CloseBracket => "]".into(),
            Key::Quote => "'".into(),
            Key::Backtick => "`".into(),
        }
    }

    /// Клавиша по имени из `settings.txt` (регистр не важен).
    pub fn by_name(name: &str) -> Option<Key> {
        let n = name.trim();
        let lower = n.to_ascii_lowercase();
        let digit = |s: &str| s.parse::<u32>().ok().filter(|v| *v <= 9);
        if n.len() == 1 {
            let c = n.chars().next()?;
            return Some(match c {
                'A'..='Z' => Key::Letter(c),
                'a'..='z' => Key::Letter(c.to_ascii_uppercase()),
                '0'..='9' => Key::Digit(c as u32 - '0' as u32),
                '-' => Key::Minus,
                '=' => Key::Equals,
                ',' => Key::Comma,
                '.' => Key::Period,
                ';' => Key::Semicolon,
                '/' => Key::Slash,
                '\\' => Key::Backslash,
                '[' => Key::OpenBracket,
                ']' => Key::CloseBracket,
                '\'' => Key::Quote,
                '`' => Key::Backtick,
                _ => return None,
            });
        }
        if let Some(d) = lower.strip_prefix('f').and_then(|s| s.parse::<u8>().ok()).filter(|v| (1..=24).contains(v)) {
            return Some(Key::F(d));
        }
        if let Some(d) =
            lower.strip_prefix("num").and_then(digit).or_else(|| lower.strip_prefix("digit").and_then(digit))
        {
            return Some(Key::Digit(d));
        }
        Some(match lower.as_str() {
            "arrowup" | "up" => Key::ArrowUp,
            "arrowdown" | "down" => Key::ArrowDown,
            "arrowleft" | "left" => Key::ArrowLeft,
            "arrowright" | "right" => Key::ArrowRight,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "home" => Key::Home,
            "end" => Key::End,
            "insert" => Key::Insert,
            "delete" | "del" => Key::Delete,
            "space" => Key::Space,
            "enter" | "return" => Key::Enter,
            "tab" => Key::Tab,
            "escape" | "esc" => Key::Escape,
            "backspace" => Key::Backspace,
            "minus" => Key::Minus,
            "equals" | "plus" => Key::Equals,
            "comma" => Key::Comma,
            "period" => Key::Period,
            "semicolon" => Key::Semicolon,
            "slash" => Key::Slash,
            "backslash" => Key::Backslash,
            "openbracket" => Key::OpenBracket,
            "closebracket" => Key::CloseBracket,
            "quote" => Key::Quote,
            "backtick" => Key::Backtick,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    Global(Action),
    App(AppAction, String),
    Device(String),
    DeviceVol(AppAction, String),
}

impl Slot {
    pub fn key(&self) -> String {
        match self {
            Self::Global(a) => format!("hotkey.{}", a.key()),
            Self::App(a, exe) => format!("apphotkey.{}.{}", a.key(), exe),
            Self::Device(id) => format!("devhotkey.{id}"),
            Self::DeviceVol(a, id) => format!("devvolkey.{}.{id}", a.key()),
        }
    }

    pub fn bindings(s: &Settings) -> impl Iterator<Item = (Self, Combo)> + '_ {
        s.hotkeys
            .iter()
            .map(|(&a, &c)| (Self::Global(a), c))
            .chain(s.app_hotkeys.iter().map(|((a, exe), &c)| (Self::App(*a, exe.clone()), c)))
            .chain(s.device_hotkeys.iter().map(|(id, &c)| (Self::Device(id.clone()), c)))
            .chain(s.device_vol_hotkeys.iter().map(|((a, id), &c)| (Self::DeviceVol(*a, id.clone()), c)))
    }

    /// Сравниваем пару Windows: например, Plus и Equals дают один VK.
    pub fn transfer(&self, s: &Settings, combo: Combo) -> Option<Transfer> {
        let mut owners =
            Self::bindings(s).filter(|(slot, c)| slot != self && (c.mods(), c.vk()) == (combo.mods(), combo.vk()));
        let (source, _) = owners.next()?;
        // Не предлагаем удалять несколько записей из вручную отредактированного файла.
        if owners.next().is_some() {
            return None;
        }
        let previous = Self::bindings(s).find(|(slot, _)| slot == self).map(|(_, c)| c);
        Some(Transfer { source, target: self.clone(), previous, combo })
    }

    pub fn assign(
        &self,
        s: &mut Settings,
        new: Option<Combo>,
        register: impl FnOnce(Combo) -> bool,
    ) -> Result<(), Conflict> {
        if let Some(c) = new {
            if Self::bindings(s).any(|(slot, other)| slot != *self && (other.mods(), other.vk()) == (c.mods(), c.vk()))
            {
                return Err(Conflict::Duplicate);
            }
            if !register(c) {
                return Err(Conflict::Unavailable);
            }
        }
        self.set_binding(s, new);
        Ok(())
    }

    fn set_binding(&self, s: &mut Settings, new: Option<Combo>) {
        fn set<K: Ord>(map: &mut std::collections::BTreeMap<K, Combo>, key: K, new: Option<Combo>) {
            if let Some(c) = new {
                map.insert(key, c);
            } else {
                map.remove(&key);
            }
        }
        match self {
            Self::Global(a) => set(&mut s.hotkeys, *a, new),
            Self::App(a, exe) => set(&mut s.app_hotkeys, (*a, exe.clone()), new),
            Self::Device(id) => set(&mut s.device_hotkeys, id.clone(), new),
            Self::DeviceVol(a, id) => set(&mut s.device_vol_hotkeys, (*a, id.clone()), new),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub source: Slot,
    pub target: Slot,
    pub previous: Option<Combo>,
    pub combo: Combo,
}

pub enum Request {
    Assign(Slot, Option<Combo>),
    Transfer(Transfer),
}

impl Request {
    pub fn target(&self) -> &Slot {
        match self {
            Self::Assign(slot, _) => slot,
            Self::Transfer(t) => &t.target,
        }
    }

    pub fn apply(&self, s: &mut Settings, register: impl FnOnce(Combo) -> bool) -> Result<bool, Conflict> {
        match self {
            Self::Assign(slot, new) => {
                slot.assign(s, *new, register)?;
                Ok(new.is_some())
            }
            Self::Transfer(t) => {
                // За время подтверждения могли измениться обе стороны переноса.
                if t.target.transfer(s, t.combo).as_ref() != Some(t) {
                    return Err(Conflict::Changed);
                }
                if !register(t.combo) {
                    return Err(Conflict::Unavailable);
                }
                t.source.set_binding(s, None);
                t.target.set_binding(s, Some(t.combo));
                Ok(true)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub enum Conflict {
    Duplicate,
    Changed,
    Unavailable,
    Invalid,
}

#[derive(Default)]
pub struct Edit {
    pub pending: Option<Request>,
    pub error: Option<Conflict>,
}

/// Общие действия.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    Open,
    Louder,
    Quieter,
    Mute,
    NextOutput,
    PrevOutput,
    Mixer,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::Open,
        Action::Louder,
        Action::Quieter,
        Action::Mute,
        Action::NextOutput,
        Action::PrevOutput,
        Action::Mixer,
    ];

    /// Имя в `settings.txt`.
    pub fn key(self) -> &'static str {
        match self {
            Action::Open => "open",
            Action::Louder => "louder",
            Action::Quieter => "quieter",
            Action::Mute => "mute",
            Action::NextOutput => "next_output",
            Action::PrevOutput => "prev_output",
            Action::Mixer => "mixer",
        }
    }

    pub fn from_key(s: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.key() == s)
    }
}

/// Действия на программу.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AppAction {
    Louder,
    Quieter,
    Mute,
}

impl AppAction {
    pub const ALL: [AppAction; 3] = [AppAction::Louder, AppAction::Quieter, AppAction::Mute];

    pub fn key(self) -> &'static str {
        match self {
            AppAction::Louder => "louder",
            AppAction::Quieter => "quieter",
            AppAction::Mute => "mute",
        }
    }

    pub fn from_key(s: &str) -> Option<AppAction> {
        AppAction::ALL.into_iter().find(|a| a.key() == s)
    }
}

/// Медиа-клавиши громкости: у них нет обычной клавиши окна, при записи их ловит хук клавиатуры.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Up,
    Down,
    Mute,
}

impl Media {
    pub const ALL: [Media; 3] = [Media::Up, Media::Down, Media::Mute];

    pub fn name(self) -> &'static str {
        match self {
            Media::Up => "VolumeUp",
            Media::Down => "VolumeDown",
            Media::Mute => "VolumeMute",
        }
    }

    /// Код клавиши Windows (`VK_VOLUME_*`).
    pub fn vk(self) -> u32 {
        match self {
            Media::Up => 0xAF,
            Media::Down => 0xAE,
            Media::Mute => 0xAD,
        }
    }

    fn by_name(name: &str) -> Option<Media> {
        Media::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(name))
    }

    /// Медиа-клавиша по коду Windows (`VK_VOLUME_*`) — для хука при записи сочетания.
    pub fn from_vk(vk: u32) -> Option<Media> {
        Media::ALL.into_iter().find(|m| m.vk() == vk)
    }
}

/// Сочетание клавиш. Медиа-клавиша, если задана, заменяет `key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: Key,
    pub media: Option<Media>,
}

const MOD_ALT: u32 = 0x1;
const MOD_CONTROL: u32 = 0x2;
const MOD_SHIFT: u32 = 0x4;
const MOD_WIN: u32 = 0x8;

impl Combo {
    /// `Ctrl+Alt+Up` → сочетание. Имена клавиш — как у egui (`Key::name`), регистр не важен.
    pub fn parse(text: &str) -> Option<Combo> {
        let mut c = Combo { ctrl: false, alt: false, shift: false, win: false, key: Key::Escape, media: None };
        let mut key = None;
        for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "alt" => c.alt = true,
                "shift" => c.shift = true,
                "win" => c.win = true,
                _ => {
                    if key.is_some() || c.media.is_some() {
                        return None;
                    }
                    match Media::by_name(part) {
                        Some(m) => c.media = Some(m),
                        None => key = Some(key_by_name(part)?),
                    }
                }
            }
        }
        match (key, c.media) {
            (Some(k), None) => c.key = k,
            (None, Some(_)) => {}
            _ => return None,
        }
        c.usable().then_some(c)
    }

    pub fn to_text(self) -> String {
        self.parts().join("+")
    }

    /// Части для показа клавишами: `["Ctrl", "Alt", "Up"]`.
    pub fn parts(self) -> Vec<String> {
        let mut v = Vec::new();
        for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.win, "Win")] {
            if on {
                v.push(name.to_string());
            }
        }
        v.push(self.media.map_or_else(|| self.key.name(), |m| m.name().to_string()));
        v
    }

    /// Не перехватывать обычный набор текста: нужен модификатор, кроме клавиш F1–F24.
    pub fn usable(self) -> bool {
        if self.media.is_some() {
            // Одинокая медиа-клавиша остаётся Windows (основное устройство): нужен модификатор.
            return self.ctrl || self.alt || self.win || self.shift;
        }
        (self.ctrl || self.alt || self.win || is_function(self.key)) && vk(self.key).is_some()
    }

    /// Модификаторы для `RegisterHotKey` (без `MOD_NOREPEAT`).
    pub fn mods(self) -> u32 {
        let mut m = 0;
        if self.alt {
            m |= MOD_ALT;
        }
        if self.ctrl {
            m |= MOD_CONTROL;
        }
        if self.shift {
            m |= MOD_SHIFT;
        }
        if self.win {
            m |= MOD_WIN;
        }
        m
    }

    pub fn vk(self) -> Option<u32> {
        match self.media {
            Some(m) => Some(m.vk()),
            None => vk(self.key),
        }
    }

    /// Нажатие в окне → сочетание (если годится). `key` — имя клавиши GPUI (`"a"`, `"up"`, `"f5"`, …).
    pub fn from_press(key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Combo> {
        let c = Combo { ctrl, alt, shift, win: false, key: Key::by_name(key)?, media: None };
        c.usable().then_some(c)
    }

    /// Нажатая в окне медиа-клавиша с модификаторами → сочетание (если годится).
    pub fn from_media(media: Media, ctrl: bool, alt: bool, shift: bool) -> Option<Combo> {
        let c = Combo { ctrl, alt, shift, win: false, key: Key::Escape, media: Some(media) };
        c.usable().then_some(c)
    }
}

fn key_by_name(name: &str) -> Option<Key> {
    Key::by_name(name)
}

fn is_function(k: Key) -> bool {
    matches!(k, Key::F(_))
}

/// Код клавиши Windows (VK_*).
pub fn vk(k: Key) -> Option<u32> {
    Some(match k {
        Key::Letter(c) => c as u32,
        Key::Digit(n) => 0x30 + n,
        Key::F(n) => 0x70 + n as u32 - 1,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Space => 0x20,
        Key::Enter => 0x0D,
        Key::Tab => 0x09,
        Key::Minus => 0xBD,
        Key::Equals => 0xBB,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        Key::Semicolon => 0xBA,
        Key::Slash => 0xBF,
        Key::Backtick => 0xC0,
        Key::OpenBracket => 0xDB,
        Key::Backslash => 0xDC,
        Key::CloseBracket => 0xDD,
        Key::Quote => 0xDE,
        Key::Escape | Key::Backspace => return None,
    })
}

/// Следующее устройство вывода по кругу (порядок — как в списке устройств).
pub fn next_output<'a>(ids: &[&'a str], current: Option<&str>, forward: bool) -> Option<&'a str> {
    if ids.is_empty() {
        return None;
    }
    let n = ids.len();
    let i = match current.and_then(|c| ids.iter().position(|id| *id == c)) {
        Some(i) if forward => (i + 1) % n,
        Some(i) => (i + n - 1) % n,
        None => 0,
    };
    Some(ids[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_media_key_only_after_registration() {
        let mut s = Settings::parse(concat!(
            "devvolkey.louder.old=Shift+VolumeUp\ndevvolkey.quieter.old=Shift+VolumeDown\n",
            "devvolkey.louder.new=Alt+VolumeUp\nhotkey.open=F1\n"
        ));
        let before = s.format();
        let combo = Combo::parse("Shift+VolumeUp").unwrap();
        let target = Slot::DeviceVol(AppAction::Louder, "new".into());
        let t = target.transfer(&s, combo).unwrap();
        assert_eq!(t.source, Slot::DeviceVol(AppAction::Louder, "old".into()));
        assert_eq!(t.previous, Combo::parse("Alt+VolumeUp"));
        assert_eq!(s.format(), before);
        let request = Request::Transfer(t);
        assert!(matches!(request.apply(&mut s, |_| false), Err(Conflict::Unavailable)));
        assert_eq!(s.format(), before);
        assert!(matches!(request.apply(&mut s, |c| c == combo), Ok(true)));
        let saved = Settings::parse(&s.format());
        assert_eq!(Slot::bindings(&saved).count(), 3);
        assert!(Slot::bindings(&saved).any(|(slot, c)| slot == target && c == combo));
        assert!(saved.format().contains("devvolkey.quieter.old=Shift+VolumeDown"));
        assert!(saved.format().contains("hotkey.open=F1"));
        assert!(target.transfer(&saved, combo).is_none());
    }

    #[test]
    fn stale_confirmation_never_overwrites_new_bindings() {
        let mut s = Settings::parse("apphotkey.mute.demo.exe=F2\n");
        let target = Slot::Device("demo".into());
        let t = target.transfer(&s, Combo::parse("F2").unwrap()).unwrap();
        for changed in [&target, &t.source] {
            changed.set_binding(&mut s, Combo::parse("F3"));
            let before = s.format();
            let result = Request::Transfer(t.clone()).apply(&mut s, |_| panic!("stale request"));
            assert!(matches!(result, Err(Conflict::Changed)));
            assert_eq!(s.format(), before);
            target.set_binding(&mut s, None);
        }
    }

    #[test]
    fn rejected_replacement_preserves_previous_binding() {
        let mut s = Settings::parse("hotkey.open=Ctrl+O\ndevvolkey.mute.demo=Ctrl+M\n");
        let slot = Slot::Global(Action::Open);
        let before = s.hotkeys.clone();
        assert!(matches!(
            slot.assign(&mut s, Combo::parse("Ctrl+M"), |_| panic!("duplicate reached Windows")),
            Err(Conflict::Duplicate)
        ));
        assert!(matches!(slot.assign(&mut s, Combo::parse("Ctrl+K"), |_| false), Err(Conflict::Unavailable)));
        assert_eq!(s.hotkeys, before);
        assert!(slot.assign(&mut s, Combo::parse("Ctrl+O"), |_| true).is_ok());
    }

    #[test]
    fn clear_only_selected_binding_and_reuse_it() {
        let mut s = Settings::parse(concat!(
            "hotkey.open=F1\napphotkey.mute.demo.exe=F2\n",
            "devhotkey.demo=F3\ndevvolkey.louder.demo=F4\n"
        ));
        let bindings: Vec<_> = Slot::bindings(&s).collect();
        assert_eq!(bindings.len(), 4);
        for (slot, combo) in bindings {
            assert!(slot.assign(&mut s, None, |_| panic!("clear attempted registration")).is_ok());
            assert_eq!(Slot::bindings(&s).count(), 3);
            assert!(Slot::bindings(&s).all(|(other, c)| other != slot && c != combo));
            assert!(slot.assign(&mut s, Some(combo), |_| true).is_ok());
        }
    }

    #[test]
    fn parse_and_print() {
        let c = Combo::parse("Ctrl+Alt+Up").unwrap();
        assert!(c.ctrl && c.alt && !c.shift && !c.win);
        assert_eq!(c.key, Key::ArrowUp);
        assert_eq!(c.to_text(), "Ctrl+Alt+Up");
        assert_eq!(Combo::parse(&c.to_text()), Some(c));
        assert_eq!(Combo::parse("ctrl + shift + f9").unwrap().to_text(), "Ctrl+Shift+F9");
        assert_eq!(Combo::parse("F13").unwrap().vk(), Some(0x7C));
    }

    #[test]
    fn media_keys_need_a_modifier() {
        let c = Combo::parse("Shift+VolumeUp").unwrap();
        assert_eq!(c.media, Some(Media::Up));
        assert_eq!(c.vk(), Some(0xAF));
        assert_eq!(c.to_text(), "Shift+VolumeUp");
        assert_eq!(Combo::parse(&c.to_text()), Some(c));
        assert_eq!(Combo::parse("ctrl+volumemute").unwrap().vk(), Some(0xAD));
        assert_eq!(Combo::parse("VolumeDown"), None);
        assert_eq!(Combo::parse("Ctrl+VolumeUp+A"), None);
        assert_eq!(Combo::parse("Ctrl+VolumeUp+VolumeDown"), None);
        assert_eq!(Combo::from_media(Media::Down, false, false, false), None);
        assert_eq!(Combo::from_media(Media::Down, false, true, false).unwrap().to_text(), "Alt+VolumeDown");
    }

    #[test]
    fn bad_or_unsafe_combos_are_rejected() {
        assert_eq!(Combo::parse("Ctrl+Чепуха"), None);
        assert_eq!(Combo::parse("Ctrl+A+B"), None);
        // Без модификатора обычная клавиша перехватила бы набор текста.
        assert_eq!(Combo::parse("A"), None);
        assert_eq!(Combo::parse("Shift+A"), None);
        assert_eq!(Combo::parse(""), None);
    }

    #[test]
    fn windows_codes_and_mods() {
        let c = Combo::parse("Ctrl+Shift+Win+M").unwrap();
        assert_eq!(c.vk(), Some(0x4D));
        assert_eq!(c.mods(), MOD_CONTROL | MOD_SHIFT | MOD_WIN);
        assert_eq!(vk(Key::ArrowDown), Some(0x28));
        assert_eq!(vk(Key::Digit(5)), Some(0x35));
        assert_eq!(vk(Key::Escape), None);
    }

    #[test]
    fn press_needs_modifier() {
        assert!(Combo::from_press("a", false, false, false).is_none());
        assert!(Combo::from_press("a", true, false, false).is_some());
        assert!(Combo::from_press("f5", false, false, false).is_some());
    }

    #[test]
    fn next_output_cycles() {
        let ids = ["a", "b", "c"];
        assert_eq!(next_output(&ids, Some("a"), true), Some("b"));
        assert_eq!(next_output(&ids, Some("c"), true), Some("a"));
        assert_eq!(next_output(&ids, None, true), Some("a"));
        assert_eq!(next_output(&ids, Some("zz"), true), Some("a"));
        assert_eq!(next_output(&[], Some("a"), true), None);
        // Назад: с первого — на последнее.
        assert_eq!(next_output(&ids, Some("a"), false), Some("c"));
        assert_eq!(next_output(&ids, Some("b"), false), Some("a"));
        assert_eq!(Action::from_key("prev_output"), Some(Action::PrevOutput));
    }

    #[test]
    fn action_keys_round_trip() {
        for a in Action::ALL {
            assert_eq!(Action::from_key(a.key()), Some(a));
        }
        for a in AppAction::ALL {
            assert_eq!(AppAction::from_key(a.key()), Some(a));
        }
    }
}
