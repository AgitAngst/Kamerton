// Kamerton — микшер громкости в трее. Без ключей — значок в трее и выпадающее окно; с ключами —
// консольные режимы проверки ядра звука (`--list`, `--watch`).

// В release-сборке своей консоли нет (программа живёт в трее); консольные ключи подключаются к консоли
// родителя (`sys::attach_console`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod cli;
mod config;
mod contrast;
mod duck;
mod flyout;
mod hotkeys;
mod icons;
mod ipc;
mod mark;
mod mark_render;
mod placement;
mod profiles;
mod rules;
mod snap;
mod sys;
mod texts;
mod tray;
mod update;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use audio::{Audio, Snapshot, Target};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::core::BOOL;

const HELP: &str = "Kamerton - tray volume mixer for Windows

Usage:
  kamerton                   run in the tray (one instance)
  kamerton --flyout [l,t,r,b] [--passive]
                             open the mixer window at the tray icon rect (the tray does this on click;
                             --passive: do not take focus, for checks)
  kamerton --list            print devices and apps, then exit
  kamerton --watch [--peaks] [--for <s>]
                             print audio events until Ctrl+C or for <s> seconds
                             (--peaks: levels every 500 ms)
  kamerton --set <target> <volume>
                             set volume: 0-100, 45%, +5 or -5 (relative to the current one)
  kamerton --mute <target> [on|off|toggle]
                             mute, unmute or toggle (toggle is the default)
  kamerton --get <target>    print volume and mute state
  kamerton --help | --version

<target> is: default (default output device), input (default input device), an app name
(as shown in the window, or its exe name without .exe) or a device name. Case does not matter;
an exact name wins over a part of a name; if several apps or devices fit, nothing is changed.
Exit codes: 0 done, 1 audio error, 2 bad arguments, 3 target not found or ambiguous.

--list, --watch and --get only read; --set and --mute change volume and mute, never devices.";

static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_ctrl(_: u32) -> BOOL {
    STOP.store(true, Ordering::SeqCst);
    true.into()
}

fn print_snapshot(s: &Snapshot) {
    for d in &s.devices {
        println!("{d}");
        for a in &d.apps {
            println!("    {a}");
        }
    }
}

fn watch(peaks: bool, limit: Option<Duration>) -> Result<(), audio::AudioError> {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(on_ctrl), true);
    }
    let start = Instant::now();
    let (audio, snapshot) = Audio::start(|| {})?;
    let mut names = snapshot.clone();
    print_snapshot(&snapshot);
    println!("watching, Ctrl+C to stop");
    let mut last_peaks = Instant::now();
    while !STOP.load(Ordering::SeqCst) && limit.is_none_or(|l| start.elapsed() < l) {
        if let Ok(e) = audio.events().recv_timeout(Duration::from_millis(100)) {
            names.apply(&e);
            println!("{:>9.3}s  {e}", start.elapsed().as_secs_f32());
        }
        if peaks && last_peaks.elapsed() >= Duration::from_millis(500) {
            last_peaks = Instant::now();
            let line: Vec<String> = audio
                .peaks()
                .into_iter()
                .filter(|(_, p)| *p > 0.0)
                .filter_map(|(t, p)| match t {
                    Target::App(k) => {
                        let d = names.device(&k.device)?;
                        let a = d.apps.iter().find(|a| a.key == k)?;
                        Some(format!("{} {:.2}", a.name, p))
                    }
                    Target::Device(_) => None,
                })
                .collect();
            if !line.is_empty() {
                println!("{:>9.3}s  peaks  {}", start.elapsed().as_secs_f32(), line.join(", "));
            }
        }
    }
    drop(audio);
    println!("stopped, subscriptions left: {}", audio::live_subscriptions());
    Ok(())
}

fn percent(v: f32) -> u32 {
    (v * 100.0).round() as u32
}

/// `--set`, `--mute`, `--get`: своё ядро звука на время одной команды; трей узнаёт об изменении от Windows.
fn run_command(cmd: cli::Command) -> Result<(), cli::CliError> {
    use cli::{CliError, Command, EXIT_AUDIO, EXIT_TARGET};
    let fail = |e: audio::AudioError| CliError {
        code: if e == audio::AudioError::NotFound { EXIT_TARGET } else { EXIT_AUDIO },
        message: e.to_string(),
    };
    let (audio, snapshot) = Audio::start(|| {}).map_err(fail)?;
    let control = audio.control();
    match cmd {
        Command::Get(t) => {
            let f = cli::find(&snapshot, &t)?;
            println!("{}: volume {}%, {}", f.label, percent(f.volume()), if f.muted() { "muted" } else { "not muted" });
        }
        Command::Set(t, level) => {
            let f = cli::find(&snapshot, &t)?;
            let plan = cli::volumes(&f, level);
            for (target, v) in &plan {
                control.set_volume(target.clone(), *v).map_err(fail)?;
            }
            let top = plan.iter().map(|p| p.1).fold(0.0, f32::max);
            println!("{}: volume {}%", f.label, percent(top));
        }
        Command::Mute(t, mode) => {
            let f = cli::find(&snapshot, &t)?;
            let muted = cli::muted_after(&f, mode);
            for (target, _, _) in &f.items {
                control.set_muted(target.clone(), muted).map_err(fail)?;
            }
            println!("{}: {}", f.label, if muted { "muted" } else { "not muted" });
        }
    }
    Ok(())
}

/// Строка журнала падений.
fn crash_line(unix: u64, version: &str, place: &str, message: &str) -> String {
    format!("{unix} v{version} {place}: {}\n", message.replace(['\r', '\n'], " "))
}

/// Паника — строка в `crash.log` рядом с настройками, потом обычный вывод Rust.
fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if let Some(dir) = config::data_dir() {
            let _ = std::fs::create_dir_all(&dir);
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                let _ = f.write_all(crash_line(unix, env!("CARGO_PKG_VERSION"), &place, &message).as_bytes());
            }
        }
        default(info);
    }));
}

use anvil_gpui::gpui::{
    App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowOptions, point,
    px, size,
};

/// Параметры всплывающего окна: без рамки и изменения размера, поверх всех, без кнопки на панели
/// задач, создаётся за экранами скрытым — место ставит содержимое на первом кадре.
fn popup_options(show: bool) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(-32000.0), px(-32000.0)),
            size: size(px(flyout::WIDTH), px(200.0)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("Kamerton".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        focus: false,
        show,
        is_resizable: false,
        // Прозрачный фон окна: при Opaque (по умолчанию) GPUI/D3D11 чистит поверхность белым,
        // и углы вне дуги корня (r=12) остаются белыми — регион окна поверхность DirectComposition
        // не обрезает. Прозрачность ставит SetWindowCompositionAttribute(2): снаружи — подложка.
        window_background: WindowBackgroundAppearance::Transparent,
        // Без минимума: плашка уже окна (260×56) — GPUI иначе клампит программный resize.
        ..Default::default()
    }
}

/// Перехватить закрытие окна: `on_close_requested` вида решает, прятать или закрывать.
fn wire_close(
    window: &mut anvil_gpui::gpui::Window,
    cx: &mut App,
    view: &anvil_gpui::gpui::Entity<flyout::FlyoutView>,
) {
    let weak = view.downgrade();
    window.on_window_should_close(cx, move |window, app_cx| {
        weak.update(app_cx, |view, _cx| view.on_close_requested(window)).unwrap_or(true)
    });
    let win_id = window.window_handle().window_id();
    cx.on_window_closed(move |cx, closed| {
        if closed == win_id {
            cx.quit();
        }
    })
    .detach();
}

/// Трей: значок и ядро звука. Второй экземпляр молча выходит.
fn run_tray() -> Result<(), String> {
    // После «Перезапустить» старый процесс ещё выходит — подождать, пока он отпустит «один экземпляр».
    let patience = if std::env::var_os(update::RESTARTED).is_some() { 50 } else { 0 };
    let mut instance = sys::single_instance();
    for _ in 0..patience {
        if instance.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        instance = sys::single_instance();
    }
    let Some(_instance) = instance else {
        return Ok(());
    };
    texts::init();
    let settings = config::Settings::load();
    let kit = flyout::kit_settings(&settings);
    let gate = flyout::Gate::new();
    let wake_gate = gate.clone();
    let (audio, snapshot) = Audio::start_quiet(move || {
        tray::refresh();
        wake_gate.open();
    })
    .map_err(|e| e.to_string())?;
    // Окно трея создаётся лениво, по первому требованию (щелчок, показ, плашка):
    // предсоздание скрытого окна при старте держало окно, его поверхность и полный
    // первый кадр (глифы, текстуры, потоки окна) в покое трея (~37 МБ private;
    // профиль gpui-tray-memory). Инициализация приложения GPUI часть модулей
    // (d3d11/dwrite) грузит и без окна — отложены именно окно и его ресурсы.
    // До создания окна процесс держит значок, звук, IPC и обновления; hwnd у Shared — пока 0.
    let shared_wake = gate.clone();
    let shared = std::sync::Arc::new(flyout::Shared::new(std::sync::Arc::new(move || shared_wake.open()), 0));
    let trace = std::env::var_os("KAMERTON_TRACE").is_some();
    let repaint_gate = gate.clone();
    update::init(move || {
        if trace && let Some(u) = update::get() {
            eprintln!("trace: update {:?}", u.state());
        }
        repaint_gate.open();
    });
    tray::start(audio.control(), shared.clone());
    ipc::start(audio.control(), shared.clone());
    let window_gate = shared.window_gate();
    anvil_gpui::application().with_quit_mode(QuitMode::Explicit).run(move |cx| {
        anvil_gpui::install(cx, &kit);
        let shared = shared.clone();
        cx.spawn(async move |cx| {
            let mut created = false;
            let mut audio = Some(audio);
            let mut snapshot = Some(snapshot);
            loop {
                window_gate.wait().await;
                if shared.is_exiting() && !created {
                    cx.update(|cx| cx.quit());
                    break;
                }
                if created || !shared.wants_window() {
                    continue;
                }
                created = true;
                let view_shared = shared.clone();
                let view_gate = gate.clone();
                let audio = audio.take().expect("window created once");
                let snapshot = snapshot.take().expect("window created once");
                let opening = cx.open_window(popup_options(false), move |window, cx| {
                    let _ = anvil_gpui::set_always_on_top(window, true);
                    let _ = anvil_gpui::set_skip_taskbar(window, true);
                    let hwnd = anvil_gpui::taskbar::window_handle(window).unwrap_or(0);
                    view_shared.set_hwnd(hwnd);
                    // Просьба открытия/плашки пришла до окна: показать под плащом
                    // (его снимет первый кадр вида), как делал Shared::open.
                    if view_shared.wants_window() {
                        sys::show_noactivate(hwnd);
                        sys::invalidate(hwnd);
                    }
                    let view = cx.new(|_cx| flyout::FlyoutView::in_tray(audio, &snapshot, view_shared, view_gate));
                    wire_close(window, cx, &view);
                    view
                });
                match opening.await {
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("window: {error}");
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
                if shared.is_exiting() {
                    cx.update(|cx| cx.quit());
                    break;
                }
            }
        })
        .detach();
    });
    Ok(())
}

/// Окно микшера Kamerton: обычное окно со всеми устройствами. Второе — выводит первое наверх.
fn run_mixer() -> Result<(), String> {
    texts::init();
    let settings = config::Settings::load();
    texts::apply(settings.lang);
    let kit = flyout::kit_settings(&settings);
    let title = texts::T::MixerApp.get();
    let snapping = std::env::var_os("KAMERTON_SNAP").is_some();
    let Some(_instance) = sys::single_mixer() else {
        sys::raise_window(title);
        return Ok(());
    };
    let gate = flyout::Gate::new();
    let wake_gate = gate.clone();
    let (audio, _snapshot) = Audio::start_quiet(move || {
        wake_gate.open();
    })
    .map_err(|e| e.to_string())?;
    let on_top = settings.mixer_on_top;
    anvil_gpui::application().run(move |cx| {
        anvil_gpui::install(cx, &kit);
        let origin = if snapping { point(px(-4000.0), px(-4000.0)) } else { point(px(0.0), px(0.0)) };
        let bounds = if snapping {
            Bounds { origin, size: size(px(960.0), px(560.0)) }
        } else {
            Bounds::centered(None, size(px(960.0), px(560.0)), cx)
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            focus: !snapping,
            show: true,
            is_resizable: false,
            // Как у всплывающего окна: прозрачный фон, иначе углы вне дуги белые от D3D Opaque.
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            if on_top {
                let _ = anvil_gpui::set_always_on_top(window, true);
            }
            let hwnd = anvil_gpui::taskbar::window_handle(window).unwrap_or(0);
            let wake_gate = gate.clone();
            let shared = std::sync::Arc::new(flyout::Shared::new(std::sync::Arc::new(move || wake_gate.open()), hwnd));
            let view = cx.new(|_cx| flyout::FlyoutView::mixer_window(audio, shared, gate.clone()));
            wire_close(window, cx, &view);
            view
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                eprintln!("window: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// Окно микшера отдельным процессом — для проверки вида (`--flyout --passive`).
/// `anchor` — «left,top,right,bottom» значка в трее; без него — угол основного монитора.
fn run_flyout(anchor: Option<&str>, passive: bool) -> Result<(), String> {
    texts::init();
    let anchor = anchor.and_then(|a| {
        let v: Vec<i32> = a.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (v.len() == 4).then(|| placement::Rect { left: v[0], top: v[1], right: v[2], bottom: v[3] })
    });
    let settings = config::Settings::load();
    let kit = flyout::kit_settings(&settings);
    let gate = flyout::Gate::new();
    let wake_gate = gate.clone();
    let (audio, snapshot) = Audio::start_quiet(move || {
        wake_gate.open();
    })
    .map_err(|e| e.to_string())?;
    // Снимок страницы настроек показывает и блок обновлений (без сети: проверка только по кнопке).
    if std::env::var_os("KAMERTON_SNAP").is_some() {
        let g = gate.clone();
        update::init(move || g.open());
    }
    anvil_gpui::application().run(move |cx| {
        anvil_gpui::install(cx, &kit);
        let opening = cx.open_window(popup_options(true), move |window, cx| {
            let _ = anvil_gpui::set_always_on_top(window, true);
            let _ = anvil_gpui::set_skip_taskbar(window, true);
            let hwnd = anvil_gpui::taskbar::window_handle(window).unwrap_or(0);
            let wake_gate = gate.clone();
            let shared = std::sync::Arc::new(flyout::Shared::new(std::sync::Arc::new(move || wake_gate.open()), hwnd));
            let view =
                cx.new(|_cx| flyout::FlyoutView::standalone(audio, &snapshot, shared, gate.clone(), anchor, passive));
            wire_close(window, cx, &view);
            view
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                eprintln!("window: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

fn main() {
    install_crash_log();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        if let Err(e) = run_tray() {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }
    sys::attach_console();
    let has = |a: &str| args.iter().any(|x| x == a);
    if has("--mixer") {
        if let Err(e) = run_mixer() {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if has("--flyout") {
        let anchor =
            args.iter().position(|x| x == "--flyout").and_then(|i| args.get(i + 1)).filter(|a| !a.starts_with("--"));
        if let Err(e) = run_flyout(anchor.map(|s| s.as_str()), has("--passive")) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(parsed) = cli::parse(&args) {
        match parsed.and_then(run_command) {
            Ok(()) => return,
            Err(e) => {
                eprintln!("error: {}", e.message);
                std::process::exit(e.code);
            }
        }
    }
    let result = if has("--version") {
        println!("Kamerton {}", env!("CARGO_PKG_VERSION"));
        Ok(())
    } else if has("--list") {
        Audio::start(|| {}).map(|(_, s)| print_snapshot(&s))
    } else if has("--watch") {
        match args.iter().position(|x| x == "--for").map(|i| args.get(i + 1).and_then(|v| v.parse::<u64>().ok())) {
            Some(None) => {
                eprintln!("error: --for needs a number of seconds");
                std::process::exit(2);
            }
            limit => watch(has("--peaks"), limit.flatten().map(Duration::from_secs)),
        }
    } else {
        println!("{HELP}");
        Ok(())
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn crash_line_is_one_line() {
        let l = super::crash_line(1_700_000_000, "0.7.0", "src/x.rs:10", "boom\nsecond");
        assert_eq!(l, "1700000000 v0.7.0 src/x.rs:10: boom second\n");
    }
}
