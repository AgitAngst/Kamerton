// Обновления изнутри программы — `anvil-update` (GitHub Releases, SHA-256, перезапуск). Проверяет трей:
// раз в минуту спрашивает, не пора ли (сама проверка — при запуске и раз в сутки, если включена);
// управляют ею «Настройки → О программе» и меню значка.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anvil_update::{Config, State, Updater};

use crate::config::Settings;

/// Переменная окружения у нового процесса после «Перезапустить»: подождать, пока старый отпустит
/// «один экземпляр».
pub const RESTARTED: &str = "KAMERTON_RESTARTED";

static UPDATER: OnceLock<Updater> = OnceLock::new();

/// Завести проверяльщика (трей, один раз). `repaint` — перерисовать окно, когда состояние сменилось.
pub fn init(repaint: impl Fn() + Send + Sync + 'static) {
    anvil_update::cleanup();
    let config = Config::new("kamerton", env!("CARGO_PKG_VERSION"), "AgitAngst/Kamerton");
    let _ = UPDATER.set(Updater::with_repaint(config, repaint));
}

pub fn get() -> Option<&'static Updater> {
    UPDATER.get()
}

/// Когда была последняя автоматическая проверка (при запуске — сразу).
static LAST_AUTO: Mutex<Option<Instant>> = Mutex::new(None);

/// Проверка при запуске и раз в сутки, если включена. Дёшево — звать по таймеру.
/// `anvil-update` без UI-фичи `auto` не даёт: срок держим сами, как оболочка Anvil на GPUI.
pub fn tick(s: &Settings) {
    if !s.check_updates {
        return;
    }
    let Some(u) = get() else { return };
    if matches!(u.state(), State::Checking | State::Downloading { .. } | State::Ready { .. }) {
        return;
    }
    let mut last = LAST_AUTO.lock().unwrap();
    if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(24 * 60 * 60)) {
        *last = Some(Instant::now());
        drop(last);
        u.check(s.prerelease, s.skip_version.as_deref(), false);
    }
}

/// Проверить сейчас (кнопка): пропущенную версию показать всё равно.
pub fn check_now(s: &Settings) {
    if let Some(u) = get() {
        *LAST_AUTO.lock().unwrap() = Some(Instant::now());
        u.check(s.prerelease, s.skip_version.as_deref(), true);
    }
}

/// Версия, которую можно поставить, — для пункта меню значка.
pub fn available() -> Option<String> {
    match get()?.state() {
        State::Available(u) if u.asset.is_some() => Some(u.version.to_string()),
        _ => None,
    }
}

/// Версия, которая уже скачана и ждёт перезапуска.
pub fn ready() -> Option<String> {
    match get()?.state() {
        State::Ready { update, .. } => Some(update.version.to_string()),
        _ => None,
    }
}

/// Запустить новую версию и закрыть трей этого процесса. `Err` — текст для пользователя.
pub fn restart(tray: isize) -> Result<(), String> {
    let u = get().ok_or("no updater")?;
    // Новый процесс наследует окружение: по нему он подождёт, пока этот выйдет.
    unsafe { std::env::set_var(RESTARTED, "1") };
    u.restart()?;
    crate::sys::post_close(tray);
    Ok(())
}

/// Состояние для вида. Обычно настоящее; со `KAMERTON_UPDATE_DEMO=uptodate|checking|available|downloading|ready|failed|ratelimit` —
/// выдуманное: так снимаются все состояния шапки «Настроек», не трогая GitHub.
pub fn view_state(u: &Updater) -> State {
    let Ok(name) = std::env::var("KAMERTON_UPDATE_DEMO") else { return u.state() };
    let update = || anvil_update::Update {
        version: anvil_update::Version::parse("1.4.0").expect("version"),
        tag: "v1.4.0".into(),
        notes: String::new(),
        page: String::new(),
        asset: Some(anvil_update::Asset { name: "kamerton-1.4.0-windows-x64.zip".into(), url: String::new(), size: 1 }),
        sums: None,
    };
    match name.as_str() {
        "checking" => State::Checking,
        "available" => State::Available(update()),
        "downloading" => State::Downloading { update: update(), done: 62, total: 100 },
        "ready" => State::Ready { update: update(), exe: std::path::PathBuf::new() },
        "failed" => State::Failed { update: None, error: "GitHub: HTTP 403".into() },
        "ratelimit" => State::Failed { update: None, error: anvil_update::errors::rate_limit(403, 23) },
        _ => State::UpToDate,
    }
}
