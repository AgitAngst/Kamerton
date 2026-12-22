// Выпадающее окно микшера на GPUI (с 1.5.0; раньше — egui на `anvil-d3d`). Живёт в процессе трея с
// самого старта (как у EarTrumpet): создано скрытым под плащом DWM, по щелчку встаёт на место, рисует
// кадр и проявляется сразу после него — без создания окна на щелчок. Пока окно закрыто, кадров нет;
// пока открыто — снимок и уровни каждый кадр (33 мс). `kamerton --flyout` — то же окно отдельным
// процессом, для проверки вида; `--mixer` — обычное окно с колонками устройств.
// Пробуждение из потоков трея и звука — ворота `Gate` (condvar + waker), задачу вида ведёт GPUI.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::{Duration, Instant};

use anvil_gpui::gpui::prelude::*;
use anvil_gpui::gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, RenderImage, Rgba,
    ScrollEvent, ScrollHandle, SharedString, Subscription, Window, canvas, div, img, point, px,
};
use anvil_gpui::{
    Button, Icon, IconButton, Menu, MenuAlign, MenuEntry, MenuItem, MenuScrim, MenuState, Palette, Segmented,
    SegmentedOption, Slider, SliderState, Switch, TabOption, Tabs, TextInput, ThemeChoice as KitThemeChoice,
    a11y::tab_stop_handle, menu_width, motion::machine::Scene, sizes, typography,
};

use crate::audio::{App as AudioApp, AppKey, Audio, Control, Device, Flow, Roles, Snapshot, Target, model};
use crate::config::{IconColor, LangPref, Settings, ThemePref, TrayIcon};
use crate::hotkeys::{Action, AppAction, Combo, Conflict, Edit, Request, Slot, Transfer};
use crate::icons::{self, DeviceKind};
use crate::mark::{self, MarkScene};
use crate::mark_render;
use crate::placement::{self, Edge, Rect as PxRect};
use crate::rules::{self, AppRule, DeviceAct, When};
use crate::sys;
use crate::texts::T;

/// Размеры окна и строк, логические пиксели (`docs/ui-guideline.md`).
pub const WIDTH: f32 = 360.0;
pub const PAD_X: f32 = 16.0;
pub const PAD_Y: f32 = 12.0;
/// Строка устройства в колонке окна микшера (`--mixer`).
pub const DEVICE_ROW: f32 = 52.0;
pub const APP_ROW: f32 = 50.0;
/// На сколько строка программы раскрывается вниз, когда наведён курсор на подпись «→ устройство».
const APP_EXTRA: f32 = 20.0;
pub const TOP: f32 = 10.0;
pub const HEADER_ROW: f32 = 36.0;
pub const ITEM_ROW: f32 = 56.0;
pub const ITEM_GAP: f32 = 2.0;
pub const DIVIDER: f32 = 9.0;
pub const MIXER_HEADER: f32 = 40.0;
/// Полоса «основное устройство без звука» над его программами — с полями 2 сверху и 6 снизу.
pub const MUTED_ROW: f32 = 52.0;
pub const BOTTOM: f32 = 8.0;
/// Строки списка устройств отступают от края окна на 4, всё остальное — на `PAD_X`.
const INSET: f32 = 4.0;
/// Поле внутри строки устройства слева и справа: значок и «без звука» встают в колонки программ.
const ITEM_PAD: f32 = PAD_X - INSET;
const SEGMENTED_W: f32 = 250.0;
const NAV_TILE: f32 = 52.0;
/// Вкладка «Настроек»: высота полосы вкладок и минимальная высота тела (одна на все вкладки — окно не прыгает).
const TAB_BODY_H: f32 = 176.0;
/// Тело вкладок страниц «Горячие клавиши», «Профили», «Правила».
const HK_BODY_H: f32 = 330.0;
const PROFILES_BODY_H: f32 = 200.0;
const RULES_BODY_H: f32 = 260.0;
/// Кнопка «устройства ввода» внизу: микрофон и стрелка.
const TOGGLE_W: f32 = 44.0;
pub const EMPTY_ROW: f32 = 30.0;
pub const FOOTER: f32 = 48.0;
const NUMBER_W: f32 = 34.0;
const BUTTON: f32 = 30.0;
const ICON: f32 = 24.0;
/// Шаг клавиш и колеса над ползунком.
const STEP: f32 = 0.02;
/// Сколько держать своё значение ползунка после движения, пока Windows не сообщила новое.
const HOLD: Duration = Duration::from_millis(400);
/// Въезд окна при открытии: расстояние и время (`docs/ui-guideline.md`, «Движение»).
const SLIDE_PX: f32 = 12.0;
/// Окно микшера: ширина колонки устройства, промежуток между группами «Вывод» и «Ввод», строка баланса.
const MIXER_COLUMN: f32 = 340.0;
const MIXER_GROUP_GAP: f32 = 24.0;
const BALANCE_ROW: f32 = 40.0;
/// Поля окна микшера и его наименьший размер (точки).
const MIXER_MARGIN: f32 = 16.0;
const MIXER_MIN: [f32; 2] = [MIXER_COLUMN + 2.0 * MIXER_MARGIN, 200.0];
const SLIDE_SECS: f32 = 0.18;
/// Окно закрылось — щелчок по значку в эти мс его не открывает: это тот же щелчок, что снял фокус.
const REOPEN_GUARD_MS: u64 = 300;

const HIDDEN: u8 = 0;
const OPENING: u8 = 1;
const OPEN: u8 = 2;
/// Окно показано плашкой громкости (не окном микшера).
const OSD: u8 = 3;

/// Плашка громкости: размер, отступ от панели задач (логические пиксели), сколько держать, сдвиг при появлении.
const OSD_W: f32 = 260.0;
const OSD_H: f32 = 56.0;
/// Высота плашки с именем устройства (сочетания громкости устройства): имя над ползунком.
const OSD_H_NAMED: f32 = 74.0;
const OSD_GAP: f32 = 24.0;
const OSD_SHOW: Duration = Duration::from_millis(1500);
const OSD_SLIDE_PX: f32 = 8.0;

/// Что показывает плашка: громкость и «без звука» устройства по умолчанию, место значка (по нему — монитор)
/// и до какого времени держать. `name` — устройство, если меняли не основное (сочетание громкости устройства).
#[derive(Debug, Clone)]
struct OsdInfo {
    anchor: PxRect,
    volume: f32,
    muted: bool,
    name: Option<String>,
    until: Instant,
}

/// Ворота пробуждения: поток трея/звука ставит флаг и будит задачу вида GPUI.
/// Образец — стенд `tools/gpui-windows` в Anvil (condvar + waker, доставка ~0,1 мс).
pub struct Gate {
    state: Mutex<GateState>,
    cond: Condvar,
}

#[derive(Default)]
struct GateState {
    dirty: bool,
    waker: Option<Waker>,
}

impl Gate {
    pub fn new() -> Arc<Gate> {
        Arc::new(Gate { state: Mutex::new(GateState::default()), cond: Condvar::new() })
    }

    /// Разбудить вид (из любого потока).
    pub fn open(&self) {
        let waker = {
            let mut st = self.state.lock().unwrap();
            st.dirty = true;
            st.waker.take()
        };
        self.cond.notify_all();
        if let Some(w) = waker {
            w.wake();
        }
    }

    /// Будущее ожидания пробуждения.
    pub fn wait(self: &Arc<Gate>) -> GateWait {
        GateWait { gate: Arc::clone(self) }
    }
}

pub struct GateWait {
    gate: Arc<Gate>,
}

/// Текст подсказки GPUI (`tooltip` у div берёт строителя вида).
struct TipView(SharedString);

impl Render for TipView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::contrast::palette(cx, window);
        div()
            .rounded(px(6.0))
            .bg(palette.popup)
            .border_1()
            .border_color(palette.border)
            .px(px(8.0))
            .py(px(4.0))
            .shadow_lg()
            .font(font_ui(12.5))
            .text_size(px(12.5))
            .text_color(palette.text)
            .child(self.0.clone())
    }
}

/// Строитель подсказки из текста.
fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> anvil_gpui::gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_window, cx| cx.new(|_| TipView(text.clone())).into()
}

/// Фон полосы внизу всплывающего окна — один корневой канвас под содержимым:
/// квадратный `bg` футера выходил за нижние скругления корня (overflow у GPUI
/// прямоугольный, регион окна поверхность DComp не режет). Контур полосы —
/// прямоугольник с нижними радиусами RADIUS_WINDOW минус рамка корня 1 px.
/// Канвас внутри самого футера ломал раскладку корня (пропадал заголовок
/// первой секции) — поэтому на уровне корня, первым ребёнком.
fn footer_backdrop(palette: Palette) -> AnyElement {
    let bg = palette.bg;
    canvas(
        move |_, _, _| (),
        move |bounds, _window, window, _cx| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let r = sizes::RADIUS_WINDOW - 1.0;
            let top = h - FOOTER;
            let mut path = PathBuilder::fill();
            path.move_to(point(px(0.0), px(top)));
            path.line_to(point(px(w), px(top)));
            path.line_to(point(px(w), px(h - r)));
            for k in 1..=6 {
                let a = std::f32::consts::FRAC_PI_2 * k as f32 / 6.0;
                path.line_to(point(px(w - r + r * a.cos()), px(h - r + r * a.sin())));
            }
            path.line_to(point(px(r), px(h)));
            for k in 1..=6 {
                let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_2 * k as f32 / 6.0;
                path.line_to(point(px(r + r * a.cos()), px(h - r + r * a.sin())));
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, bg);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

impl Future for GateWait {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        let mut st = self.gate.state.lock().unwrap();
        if st.dirty {
            st.dirty = false;
            Poll::Ready(())
        } else {
            st.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// Устройства одного направления: по умолчанию — первым.
fn of_flow(s: &Snapshot, flow: Flow) -> Vec<&Device> {
    let mut v: Vec<&Device> = s.devices.iter().filter(|d| d.flow == flow).collect();
    v.sort_by_key(|d| !d.is_default);
    v
}

/// Устройства вывода: по умолчанию — первым.
pub fn outputs(s: &Snapshot) -> Vec<&Device> {
    of_flow(s, Flow::Render)
}

/// Программы устройства в окне: у записи — без «Системных звуков».
fn shown_apps(d: &Device) -> Vec<&AudioApp> {
    d.apps.iter().filter(|a| !(d.flow == Flow::Capture && a.system)).collect()
}

/// Программы направления для микшера: сначала у устройства по умолчанию, затем у остальных.
/// «Системные звуки» есть у каждого устройства — в микшере только у устройства по умолчанию.
pub fn mixer_apps<'a>(devs: &[&'a Device]) -> Vec<(&'a Device, &'a AudioApp)> {
    devs.iter()
        .flat_map(|d| shown_apps(d).into_iter().filter(|a| !a.system || d.is_default).map(move |a| (*d, a)))
        .collect()
}

/// Высота строк программ: нет программ — строка «Нет программ со звуком».
fn apps_height(n: usize) -> f32 {
    if n == 0 { EMPTY_ROW } else { n as f32 * APP_ROW }
}

/// Основное устройство направления «без звука» — его программ не слышно, над ними полоса.
fn default_muted<'a>(devs: &[&'a Device]) -> Option<&'a Device> {
    devs.iter().find(|d| d.is_default && d.muted).copied()
}

/// Раздел направления: заголовок и список устройств, черта, заголовок программ, полоса «без звука», программы.
fn section_height(devs: &[&Device]) -> f32 {
    let muted = if default_muted(devs).is_some() { MUTED_ROW } else { 0.0 };
    HEADER_ROW
        + devs.len() as f32 * (ITEM_ROW + ITEM_GAP)
        + DIVIDER
        + MIXER_HEADER
        + muted
        + apps_height(mixer_apps(devs).len())
}

/// Высота содержимого окна: от неё место окна считается ещё до кадра.
pub fn content_height(s: &Snapshot, expanded: bool) -> f32 {
    let outs = outputs(s);
    let ins = if expanded { of_flow(s, Flow::Capture) } else { Vec::new() };
    if outs.is_empty() && ins.is_empty() {
        return TOP + EMPTY_ROW + BOTTOM + FOOTER;
    }
    let mut h = TOP;
    if !outs.is_empty() {
        h += section_height(&outs);
    }
    if !ins.is_empty() {
        if !outs.is_empty() {
            h += DIVIDER;
        }
        h += section_height(&ins);
    }
    h + BOTTOM + FOOTER
}

/// Программу тянут на другое устройство.
#[derive(Clone)]
struct DragApp {
    key: AppKey,
    name: String,
    image: Option<Arc<RenderImage>>,
    flow: Flow,
    unavailable: Option<T>,
}

/// Одинаковое условие для рамки, курсора и начала переноса. Снимок уже очищен от скрытых устройств.
fn drag_unavailable(snapshot: &Snapshot, app: &AudioApp, flow: Flow) -> Option<T> {
    if app.system || !snapshot.can_route {
        Some(T::RouteUnavailable)
    } else if !snapshot.devices.iter().any(|d| d.flow == flow && d.id != app.key.device) {
        Some(T::RouteMissing)
    } else {
        None
    }
}

/// Назначение Windows и фактическая сессия могут различаться до следующего воспроизведения.
fn assigned_device<'a>(a: &AudioApp, devices: &'a [Device], flow: Flow) -> Option<&'a Device> {
    let id = a.pinned.as_ref()?;
    devices.iter().find(|d| d.flow == flow && d.id == *id)
}

fn move_demo(snapshot: &mut Snapshot, key: &AppKey, to: Option<&str>) -> bool {
    let Some(from) = snapshot.devices.iter().position(|d| d.id == key.device) else { return false };
    let flow = snapshot.devices[from].flow;
    let Some(dest) = snapshot.devices.iter().position(|d| d.flow == flow && to.map_or(d.is_default, |id| d.id == id))
    else {
        return false;
    };
    let Some(index) = snapshot.devices[from].apps.iter().position(|a| !a.system && a.key == *key) else { return false };
    let mut app = snapshot.devices[from].apps.remove(index);
    app.key.device.clone_from(&snapshot.devices[dest].id);
    app.pinned = to.map(str::to_owned);
    snapshot.devices[dest].apps.push(app);
    true
}

struct Spot {
    anchor: PxRect,
    work: PxRect,
    edge: Edge,
    scale: f32,
}

impl Spot {
    fn at(anchor: PxRect) -> Spot {
        let (mon, work, scale) = sys::monitor_at((anchor.left + anchor.right) / 2, (anchor.top + anchor.bottom) / 2);
        Spot { anchor, work, edge: placement::taskbar_edge(mon, work), scale }
    }
}

/// Общее у окна и трея: состояние окна и просьбы трея (открыть у значка, закрыть, выйти).
pub struct Shared {
    hwnd: AtomicIsize,
    state: AtomicU8,
    hidden_at: AtomicU64,
    /// Когда последнее открытие поставлено (восстановление зависшего OPENING в toggle).
    opened_at: AtomicU64,
    /// Открыть у этого места; `true` — по щелчку: взять фокус и закрываться, когда он потерян.
    pending: Mutex<Option<(PxRect, bool)>>,
    close: AtomicBool,
    exiting: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Отдельные ворота создания окна трея: просьба показать окно при hwnd=0
    /// (окно ещё не создано) будит задачу приложения, а не задачу вида —
    /// у общих ворот один слот waker, гонка потеряла бы пробуждение.
    window_gate: Arc<Gate>,
    /// Настройки — общие у окна (пишет) и трея (горячие клавиши).
    pub settings: Mutex<Settings>,
    /// Зарегистрировалось ли сочетание: ключ — строка из `settings.txt` (`hotkey.louder`, …).
    pub hotkey_free: Mutex<HashMap<String, bool>>,
    pub hotkey_edit: Mutex<Edit>,
    /// Окно записывает сочетание: трей снимает свои, чтобы нажатие дошло до окна.
    pub capturing: AtomicBool,
    /// Колесо вне открытого окна меняет громкость — копия настройки для хука мыши (без блокировки).
    pub wheel_outside: AtomicBool,
    /// Прогон на утечки: открыть, но не снимать плащ.
    ghost: AtomicBool,
    /// Плашка громкости, пока показана (состояние `OSD`).
    osd: Mutex<Option<OsdInfo>>,
}

impl Shared {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>, hwnd: isize) -> Shared {
        let settings = Settings::load();
        let wheel = settings.wheel_outside;
        let s = Shared {
            hwnd: AtomicIsize::new(hwnd),
            state: AtomicU8::new(HIDDEN),
            hidden_at: AtomicU64::new(0),
            opened_at: AtomicU64::new(0),
            pending: Mutex::new(None),
            close: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            wake,
            window_gate: Gate::new(),
            settings: Mutex::new(settings),
            hotkey_free: Mutex::new(HashMap::new()),
            hotkey_edit: Mutex::default(),
            capturing: AtomicBool::new(false),
            wheel_outside: AtomicBool::new(false),
            ghost: AtomicBool::new(false),
            osd: Mutex::new(None),
        };
        s.wheel_outside.store(wheel, Ordering::SeqCst);
        s
    }

    /// Показать плашку громкости (из потока трея) или продлить уже показанную.
    pub fn show_osd(&self, anchor: PxRect, volume: f32, muted: bool, name: Option<String>) {
        if std::env::var_os("KAMERTON_TRACE").is_some() {
            eprintln!(
                "trace: osd requested, state {}, volume {volume}, muted {muted}",
                self.state.load(Ordering::SeqCst)
            );
        }
        if !self.settings.lock().unwrap().osd {
            return;
        }
        if matches!(self.state.load(Ordering::SeqCst), OPEN | OPENING) {
            return;
        }
        *self.osd.lock().unwrap() = Some(OsdInfo { anchor, volume, muted, name, until: Instant::now() + OSD_SHOW });
        if self.state.compare_exchange(HIDDEN, OSD, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            // Окна ещё может не быть (hwnd=0): просьбу подберёт задача создания окна.
            let hwnd = self.hwnd.load(Ordering::SeqCst);
            if hwnd != 0 {
                sys::show_noactivate(hwnd);
                sys::invalidate(hwnd);
            }
        }
        self.window_gate.open();
        (self.wake)();
    }

    /// Прогон на утечки: открыть как обычно, но оставить под плащом.
    pub fn open_ghost(&self, anchor: PxRect) {
        self.ghost.store(true, Ordering::SeqCst);
        self.open(anchor, false);
    }

    /// Попросить окно закрыться (из другого потока).
    pub fn request_close(&self) {
        self.close.store(true, Ordering::SeqCst);
        (self.wake)();
        let hwnd = self.hwnd();
        if hwnd != 0 {
            sys::invalidate(hwnd);
        }
    }

    /// Окно уже создано с этим hwnd (ленивое создание окна трея).
    pub fn set_hwnd(&self, hwnd: isize) {
        self.hwnd.store(hwnd, Ordering::SeqCst);
    }

    /// Есть просьба, ради которой нужно (или было нужно) окно: открытие или плашка.
    pub fn wants_window(&self) -> bool {
        self.pending.lock().unwrap().is_some() || self.osd.lock().unwrap().is_some()
    }

    /// «Выход» уже выбран.
    pub fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::SeqCst)
    }

    /// Ворота создания окна (задача приложения в `run_tray`).
    pub fn window_gate(&self) -> Arc<Gate> {
        Arc::clone(&self.window_gate)
    }

    pub fn is_open(&self) -> bool {
        self.state.load(Ordering::SeqCst) == OPEN
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd.load(Ordering::SeqCst)
    }

    /// Снимок без скрытого пользователем.
    pub fn visible(&self, s: &Snapshot) -> Snapshot {
        let st = self.settings.lock().unwrap();
        model::visible(s, &st.hidden_apps, &st.hidden_devices)
    }

    /// Отдельный микшер тоже может скрывать источники.
    pub fn reload_visibility(&self) {
        self.settings.lock().unwrap().reload_mixer();
    }

    pub fn request_repaint(&self) {
        (self.wake)();
    }

    pub fn expanded(&self) -> bool {
        self.settings.lock().unwrap().expanded
    }

    /// Щелчок по значку: открыто — закрыть; закрыто — открыть у значка; открывается —
    /// ничего, кроме восстановления зависшего открытия (см. OPENING ниже).
    pub fn toggle(&self, anchor: PxRect) {
        match self.state.load(Ordering::SeqCst) {
            OPEN => {
                self.close.store(true, Ordering::SeqCst);
                (self.wake)();
            }
            HIDDEN if sys::now_ms().saturating_sub(self.hidden_at.load(Ordering::SeqCst)) > REOPEN_GUARD_MS => {
                self.open(anchor, true)
            }
            // Плашка не окно микшера: щелчок по значку открывает его сразу.
            OSD => self.open(anchor, true),
            // Зависшее открытие (кадр не состоялся дольше 1,5 с — напр., потерянное
            // пробуждение): повторный толчок показом и воротами, без смены состояния
            // и без постоянной перерисовки. До окна (hwnd=0) толчок не нужен — там
            // pending подберёт строитель.
            OPENING
                if self.hwnd() != 0 && sys::now_ms().saturating_sub(self.opened_at.load(Ordering::SeqCst)) > 1500 =>
            {
                let hwnd = self.hwnd();
                sys::show_noactivate(hwnd);
                sys::invalidate(hwnd);
                self.opened_at.store(sys::now_ms(), Ordering::SeqCst);
                self.window_gate.open();
                (self.wake)();
            }
            _ => {}
        }
    }

    /// Просьба извне (канал Antresol): закрыто или плашка — открыть у значка, как щелчком; открыто — оставить.
    pub fn show(&self, anchor: PxRect) {
        if matches!(self.state.load(Ordering::SeqCst), HIDDEN | OSD) {
            self.open(anchor, true);
        }
    }

    /// Открыть окно у `anchor`. Спрятанному окну Windows не шлёт WM_PAINT, поэтому сначала показать его
    /// под плащом (невидимым, без фокуса), потом попросить кадр.
    pub fn open(&self, anchor: PxRect, by_click: bool) {
        if std::env::var_os("KAMERTON_TRACE").is_some() {
            eprintln!("trace: open requested at {} ms", sys::now_ms() % 100_000);
        }
        *self.osd.lock().unwrap() = None;
        *self.pending.lock().unwrap() = Some((anchor, by_click));
        // Забытая просьба закрытия (request_close без окна/ghost) не должна
        // закрывать окно сразу после открытия.
        self.close.store(false, Ordering::SeqCst);
        self.opened_at.store(sys::now_ms(), Ordering::SeqCst);
        self.state.store(OPENING, Ordering::SeqCst);
        // Окна ещё может не быть (hwnd=0, ленивое создание): показ сделает
        // строитель окна, здесь только просьба и пробуждения.
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            sys::show_noactivate(hwnd);
            sys::invalidate(hwnd);
        }
        self.window_gate.open();
        (self.wake)();
    }

    /// «Выход» из меню трея: закрыть окно по-настоящему (обычно закрытие его только прячет).
    /// Окна ещё может не быть: тогда будим задачу приложения — она выйдет явно.
    pub fn exit(&self) {
        self.exiting.store(true, Ordering::SeqCst);
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            sys::post_close(hwnd);
        }
        self.window_gate.open();
        (self.wake)();
    }
}

/// Что показывает окно.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Mixer,
    Hotkeys,
    Profiles,
    Rules,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeyTab {
    General,
    Devices,
    Apps,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfilesTab {
    Memory,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RulesTab {
    Limit,
    Duck,
    Apps,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Look,
    Window,
    System,
    Hidden,
}

/// Где стоит плашка громкости: левый верхний угол и размер (физические пиксели), масштаб, сторона панели
/// задач и начало сдвига при появлении.
#[derive(Debug, Clone, Copy)]
struct OsdPlace {
    x: i32,
    y: i32,
    h: i32,
    scale: f32,
    edge: Edge,
    slide: Option<Instant>,
}

/// Знак 56 в «О программе»: фейдеры при первом показе раздела после открытия «Настроек», в покое — как файл.
struct AboutMark {
    clock: Instant,
    scene: MarkScene,
    played: bool,
    image: Option<Arc<RenderImage>>,
    /// Что сейчас в картинке: размер в пикселях, цвет и положения ручек.
    shown: Option<(u32, IconColor, [i32; 2])>,
}

impl AboutMark {
    fn new() -> AboutMark {
        AboutMark {
            clock: Instant::now(),
            scene: MarkScene::new(mark_render::home(64), mark::STRIKE_HZ, true),
            played: false,
            image: None,
            shown: None,
        }
    }
}

/// Тема из настроек для набора; `KAMERTON_THEME` (проверка вида) важнее.
fn theme_choice(pref: ThemePref) -> KitThemeChoice {
    match std::env::var("KAMERTON_THEME").ok().as_deref() {
        Some("light") => return KitThemeChoice::Light,
        Some("dark") => return KitThemeChoice::Dark,
        _ => {}
    }
    match pref {
        ThemePref::System => KitThemeChoice::System,
        ThemePref::Light => KitThemeChoice::Light,
        ThemePref::Dark => KitThemeChoice::Dark,
    }
}

fn kit_lang(pref: LangPref) -> anvil_gpui::Lang {
    crate::texts::apply(pref);
    if crate::texts::english() { anvil_gpui::Lang::En } else { anvil_gpui::Lang::Ru }
}

/// Настройки набора из настроек программы (тема, язык; акцент — как раньше, BLUE).
pub fn kit_settings(settings: &Settings) -> anvil_gpui::KitSettings {
    anvil_gpui::KitSettings {
        theme: theme_choice(settings.theme),
        language: kit_lang(settings.lang),
        accent: anvil_gpui::AccentChoice::Blue,
        ..Default::default()
    }
}

/// Границы блоков устройств прошлого кадра — цели перетаскивания.
type TargetBounds = Rc<RefCell<Vec<(String, Flow, Bounds<Pixels>)>>>;

/// Открытое контекстное меню строки.
struct OpenMenu {
    kind: MenuKind,
    anchor: Bounds<Pixels>,
    state: MenuState,
    focus_items: Vec<FocusHandle>,
    container: FocusHandle,
    /// Данные пунктов на момент открытия.
    data: MenuData,
}

#[derive(Clone)]
enum MenuKind {
    Device,
    App,
}

#[derive(Clone)]
struct MenuData {
    hotkeys: bool,
    /// Ключ устройства или программы (exe|устройство).
    key: String,
    is_default: bool,
    is_comm: bool,
    muted: bool,
    /// Для программы: пара (ключ программы, закреплённое устройство).
    app_key: Option<AppKey>,
    pinned: Option<String>,
    can_route: bool,
    /// Устройства направления выпадающего меню: (id, имя).
    devices: Vec<(String, String)>,
}

/// Обработчик выбора выпадающего списка: (вид, индекс, окно, контекст).
type PickHandler = Rc<dyn Fn(&mut FlyoutView, usize, &mut Window, &mut Context<FlyoutView>) + 'static>;

/// Клавиатурная активация контрола: (вид, окно, контекст).
type Activation = Rc<dyn Fn(&mut FlyoutView, &mut Window, &mut Context<FlyoutView>) + 'static>;

/// Ключ фокуса пункта выпадающего списка.
fn dd_item_focus_key(dropdown: &str, idx: usize) -> String {
    format!("dd-item:{dropdown}:{idx}")
}

fn dropdown_step(index: usize, len: usize, down: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(if down { index.saturating_add(1) } else { index.saturating_sub(1) }.min(last))
}

/// Разобрать ключ фокуса пункта списка обратно.
fn parse_dd_item_focus_key(key: &str) -> Option<(&str, usize)> {
    let rest = key.strip_prefix("dd-item:")?;
    let (dropdown, idx) = rest.rsplit_once(':')?;
    Some((dropdown, idx.parse().ok()?))
}

/// Данные открытого выпадающего списка: строки, выбранная и действие выбора.
#[derive(Clone)]
struct DropdownData {
    labels: Vec<String>,
    selected: Option<usize>,
    pick: PickHandler,
}

/// Вид окна: всплывающее, отдельное (`--flyout`) или окно микшера (`--mixer`).
pub struct FlyoutView {
    /// Ядро звука; в трее оно общее с значком (тот же `Control`).
    _audio: Audio,
    control: Control,
    hwnd: isize,
    shared: Arc<Shared>,
    gate: Arc<Gate>,
    /// Отдельный процесс: закрытие окна — выход.
    standalone: bool,
    /// Это окно микшера (`--mixer`): обычное окно, устройства колонками.
    mixer: bool,
    spot: Option<Spot>,
    want_h: f32,
    /// Измеренная высота страницы (прошлым кадром).
    page_measure: Rc<RefCell<f32>>,
    /// Насколько раскрыты строки программ в этом кадре (прибавляется к высоте окна).
    row_extra: f32,
    /// Раскрытие строк, насчитанное текущим кадром (высота окна берётся со следующего).
    row_extra_next: f32,
    by_click: bool,
    was_focused: bool,
    /// Снять плащ после ближайшего `Present` — кадр уже на месте.
    reveal: bool,
    /// Первый кадр в трее отрисован (прогрев): дальше окно можно прятать.
    started: bool,
    frames: u32,
    held: HashMap<Target, (f32, Instant)>,
    icons: HashMap<String, Option<Arc<RenderImage>>>,
    page: Page,
    from_settings: bool,
    help: Option<&'static str>,
    deleting: Option<usize>,
    focus_app: Option<String>,
    deleting_app: Option<String>,
    capture: Option<Slot>,
    transfer: Option<Transfer>,
    /// Нажатая при записи медиа-клавиша (хук клавиатуры положил её сюда и разбудил ворота).
    media_press: Arc<Mutex<Option<Combo>>>,
    /// Останов хука медиа-клавиш: флаг для потока хука.
    hook_stop: Arc<AtomicBool>,
    hook_thread: Option<std::thread::JoinHandle<()>>,
    slide: Option<Instant>,
    /// Полный снимок (со скрытым) — для раздела «Скрытое».
    all: Snapshot,
    /// Куда поставили окно в последний раз (x, y, ширина, высота) — сверка после смены масштаба.
    placed: Cell<Option<[i32; 4]>>,
    /// Окно микшера: под какой размер содержимого (физические пиксели) его подогнали в последний раз.
    fitted: Cell<Option<[i32; 2]>>,
    /// Границы блоков устройств прошлого кадра — цели перетаскивания.
    target_bounds: TargetBounds,
    /// Границы частей строк прошлого кадра (`slider:<ключ>`, `mute:<ключ>`, `row:<ключ>`) —
    /// защита щелчка по строке от щелчков по ползунку и кнопке.
    click_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    about: AboutMark,
    icon_color: Option<IconColor>,
    had_focus: bool,
    settings_tab: SettingsTab,
    hotkeys_tab: HotkeyTab,
    profiles_tab: ProfilesTab,
    rules_tab: RulesTab,
    osd_at: Option<OsdPlace>,
    osd_reveal: bool,
    /// Ручки фокуса по строковому ключу (живут весь показ вида).
    focus_map: HashMap<String, FocusHandle>,
    /// Клавиатурная активация (Enter/Space) по ключу фокуса для своих div-контролов.
    activators: HashMap<String, Activation>,
    slider_states: HashMap<String, SliderState>,
    /// Что было перетаскиваемым ползунком в прошлом кадре (для звука отпускания).
    dragging_sliders: Vec<String>,
    /// Какое сочетание сейчас записывается и куда ушёл фокус (для `M` у ползунка).
    slider_targets: HashMap<String, Target>,
    open_menu: Option<OpenMenu>,
    /// Открытый выпадающий список: ключ и данные последнего отрисованного поля.
    open_dropdown: Option<String>,
    dropdown_data: HashMap<String, DropdownData>,
    dropdown_scrolls: HashMap<String, ScrollHandle>,
    profile_inputs: HashMap<usize, Entity<TextInput>>,
    /// Кэш картинок значков трея для сегментов «В трее».
    tray_glyphs: HashMap<String, Arc<RenderImage>>,
    /// Измеренный размер содержимого окна микшера прошлого кадра (логические px).
    mixer_measure: Rc<RefCell<[f32; 2]>>,
    drag: Option<DragState>,
    route_details: Option<AppKey>,
    demo: Option<Snapshot>,
    /// Раскрытие строки программы (подпись «→ устройство»): прогресс 0..1 по ключу.
    expand_progress: HashMap<String, f32>,
    route_notice: Option<(Instant, String)>,
    body_scroll: ScrollHandle,
    page_scroll: ScrollHandle,
    mixer_scroll: ScrollHandle,
    last_frame: Instant,
    /// Подписка на активацию окна (потеря фокуса закрывает окно щелчка).
    _activation: Option<Subscription>,
    /// Корневому div уже дали фокус в этом открытии (иначе GPUI без сфокусированного
    /// элемента не доводит клавиши до корневого обработчика — Esc сразу после открытия мёртв).
    root_focus_done: bool,
    /// Задачи вида (пробуждение и таймер перерисовки), держать живыми.
    tasks: Vec<anvil_gpui::gpui::Task<()>>,
    tasks_started: bool,
}

/// Устройство-цель перетаскивания под точкой `pos` (того же направления, не своё).
fn drag_target_at(
    bounds: &[(String, Flow, Bounds<Pixels>)],
    flow: Flow,
    own: &str,
    pos: Point<Pixels>,
) -> Option<String> {
    bounds.iter().find(|(id, f, b)| *f == flow && id != own && b.contains(&pos)).map(|(id, _, _)| id.clone())
}

struct DragState {
    app: DragApp,
    origin: Point<Pixels>,
    pos: Point<Pixels>,
    moved: bool,
    cancelled: bool,
}

impl DragState {
    fn new(app: DragApp, origin: Point<Pixels>) -> Self {
        Self { app, origin, pos: origin, moved: false, cancelled: false }
    }

    fn show_preview(&self) -> bool {
        self.moved && !self.cancelled
    }

    fn update(&mut self, pos: Point<Pixels>) {
        self.pos = pos;
        self.moved |= f32::from(self.origin.x - pos.x).hypot(f32::from(self.origin.y - pos.y)) >= 4.0;
    }
}

impl FlyoutView {
    fn make(
        audio: Audio,
        shared: Arc<Shared>,
        gate: Arc<Gate>,
        standalone: bool,
        mixer: bool,
        want_h: f32,
    ) -> FlyoutView {
        FlyoutView {
            control: audio.control(),
            _audio: audio,
            hwnd: shared.hwnd(),
            shared,
            gate,
            standalone,
            mixer,
            spot: None,
            want_h,
            page_measure: Rc::new(RefCell::new(460.0)),
            row_extra: 0.0,
            row_extra_next: 0.0,
            by_click: false,
            was_focused: false,
            reveal: false,
            started: false,
            frames: 0,
            held: HashMap::new(),
            icons: HashMap::new(),
            page: Page::Mixer,
            from_settings: false,
            help: None,
            focus_app: None,
            deleting_app: None,
            deleting: None,
            capture: None,
            transfer: None,
            media_press: Arc::new(Mutex::new(None)),
            hook_stop: Arc::new(AtomicBool::new(false)),
            hook_thread: None,
            slide: None,
            all: Snapshot::default(),
            placed: Cell::new(None),
            fitted: Cell::new(None),
            target_bounds: Rc::new(RefCell::new(Vec::new())),
            click_bounds: Rc::new(RefCell::new(HashMap::new())),
            about: AboutMark::new(),
            icon_color: None,
            had_focus: false,
            settings_tab: SettingsTab::Look,
            hotkeys_tab: HotkeyTab::General,
            profiles_tab: ProfilesTab::Memory,
            rules_tab: RulesTab::Limit,
            osd_at: None,
            osd_reveal: false,
            focus_map: HashMap::new(),
            activators: HashMap::new(),
            slider_states: HashMap::new(),
            dragging_sliders: Vec::new(),
            slider_targets: HashMap::new(),
            open_menu: None,
            open_dropdown: None,
            dropdown_data: HashMap::new(),
            dropdown_scrolls: HashMap::new(),
            profile_inputs: HashMap::new(),
            tray_glyphs: HashMap::new(),
            mixer_measure: Rc::new(RefCell::new([0.0, 0.0])),
            drag: None,
            route_details: None,
            demo: demo_snapshot(),
            expand_progress: HashMap::new(),
            route_notice: None,
            body_scroll: ScrollHandle::new(),
            page_scroll: ScrollHandle::new(),
            mixer_scroll: ScrollHandle::new(),
            last_frame: Instant::now(),
            _activation: None,
            root_focus_done: false,
            tasks: Vec::new(),
            tasks_started: false,
        }
    }

    /// Окно в процессе трея: создаётся при старте спрятанным под плащом и ждёт щелчка.
    /// Первый кадр (прогрев) нарисуется и окно спрячется — см. `after_frame`.
    pub fn in_tray(audio: Audio, snapshot: &Snapshot, shared: Arc<Shared>, gate: Arc<Gate>) -> FlyoutView {
        sys::cloak(shared.hwnd(), true);
        let mut f = FlyoutView::make(audio, shared, gate, false, false, 0.0);
        f.want_h = content_height(snapshot, f.shared.expanded());
        f
    }

    /// Отдельный процесс `--flyout`: открыто сразу. `anchor` — прямоугольник значка; `None` — угол
    /// рабочей области основного монитора. `passive` — для проверки вида: не брать фокус и не
    /// закрываться без него.
    pub fn standalone(
        audio: Audio,
        snapshot: &Snapshot,
        shared: Arc<Shared>,
        gate: Arc<Gate>,
        anchor: Option<PxRect>,
        passive: bool,
    ) -> FlyoutView {
        let by_click = anchor.is_some() && !passive;
        let anchor = anchor.unwrap_or_else(|| {
            let (_, work, _) = sys::monitor_at(0, 0);
            PxRect { left: work.right - 1, top: work.bottom - 1, right: work.right, bottom: work.bottom }
        });
        *shared.pending.lock().unwrap() = Some((anchor, by_click));
        shared.state.store(OPENING, Ordering::SeqCst);
        let mut f = FlyoutView::make(audio, shared, gate, true, false, 0.0);
        f.want_h = content_height(snapshot, f.shared.expanded());
        // Проверка вида: `KAMERTON_PAGE=hotkeys|profiles|rules|settings` — сразу страница.
        match std::env::var("KAMERTON_PAGE").as_deref() {
            Ok("reassign") if std::env::var_os("KAMERTON_SNAP").is_some() => {
                f.page = Page::Hotkeys;
                let demo = Settings::parse("devvolkey.louder.demo=Shift+VolumeUp\nhotkey.louder=F9\n");
                f.transfer = Slot::Global(Action::Louder).transfer(&demo, Combo::parse("Shift+VolumeUp").unwrap());
            }
            Ok("hotkeys") => {
                f.page = Page::Hotkeys;
                f.hotkeys_tab = match std::env::var("KAMERTON_TAB").as_deref() {
                    Ok("devices") => HotkeyTab::Devices,
                    Ok("apps") => HotkeyTab::Apps,
                    _ => HotkeyTab::General,
                };
            }
            Ok("profiles") => {
                f.page = Page::Profiles;
                f.profiles_tab = if std::env::var("KAMERTON_TAB").as_deref() == Ok("list") {
                    ProfilesTab::List
                } else {
                    ProfilesTab::Memory
                };
            }
            Ok("rules") => {
                f.page = Page::Rules;
                f.rules_tab = match std::env::var("KAMERTON_TAB").as_deref() {
                    Ok("duck") => RulesTab::Duck,
                    Ok("apps") => RulesTab::Apps,
                    _ => RulesTab::Limit,
                };
            }
            Ok("settings") => {
                f.page = Page::Settings;
                f.settings_tab = match std::env::var("KAMERTON_TAB").as_deref() {
                    Ok("window") => SettingsTab::Window,
                    Ok("system") => SettingsTab::System,
                    Ok("hidden") => SettingsTab::Hidden,
                    _ => SettingsTab::Look,
                };
            }
            // Вид плашки громкости: `KAMERTON_OSD=<проценты>[m]`, держится час.
            Ok("osd") => {
                let spec = std::env::var("KAMERTON_OSD").unwrap_or_default();
                let volume: f32 = spec.trim_end_matches('m').parse().unwrap_or(45.0);
                *f.shared.pending.lock().unwrap() = None;
                *f.shared.osd.lock().unwrap() = Some(OsdInfo {
                    anchor,
                    volume: volume / 100.0,
                    muted: spec.ends_with('m'),
                    name: std::env::var("KAMERTON_OSD_NAME").ok(),
                    until: Instant::now() + Duration::from_secs(3600),
                });
                f.shared.state.store(OSD, Ordering::SeqCst);
            }
            _ => {}
        }
        if f.page != Page::Mixer {
            f.want_h = *f.page_measure.borrow();
        }
        f
    }

    /// Окно микшера (`kamerton --mixer`): обычное окно, все устройства колонками.
    pub fn mixer_window(audio: Audio, shared: Arc<Shared>, gate: Arc<Gate>) -> FlyoutView {
        if let Some(r) = shared.settings.lock().unwrap().mixer_rect
            && std::env::var_os("KAMERTON_SNAP").is_none()
        {
            sys::place_normal(shared.hwnd(), r);
        }
        shared.state.store(OPEN, Ordering::SeqCst);
        let color = shared.settings.lock().unwrap().tray_color;
        sys::set_window_icon(shared.hwnd(), color);
        let mut f = FlyoutView::make(audio, shared, gate, true, true, 0.0);
        f.icon_color = Some(color);
        f
    }

    /// Запомнить клавиатурную активацию контрола по его ключу фокуса.
    fn register_activation(
        &mut self,
        key: &str,
        f: impl Fn(&mut FlyoutView, &mut Window, &mut Context<FlyoutView>) + 'static,
    ) {
        self.activators.insert(key.to_string(), Rc::new(f));
    }

    /// Ручка фокуса по ключу: создаётся один раз и живёт в виде.
    fn focus_for(&mut self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.focus_map.entry(key.to_string()).or_insert_with(|| tab_stop_handle(cx)).clone()
    }

    /// Состояние ползунка по ключу.
    fn slider_state(&mut self, key: &str) -> SliderState {
        self.slider_states.entry(key.to_string()).or_default().clone()
    }

    fn shown_value(&mut self, target: &Target, actual: f32) -> f32 {
        match self.held.get(target) {
            Some((v, at)) if at.elapsed() < HOLD => *v,
            _ => {
                self.held.remove(target);
                actual
            }
        }
    }

    fn set_volume(&mut self, target: Target, v: f32) {
        if self.drag.is_some() {
            return;
        }
        if self.demo.is_some() && std::env::var_os("KAMERTON_TRACE").is_some() {
            eprintln!("trace: demo volume {v}");
        }
        self.held.insert(target.clone(), (v, Instant::now()));
        if self.demo.is_none() {
            let _ = self.control.set_volume(target, v);
        }
    }

    /// Поставить окно по месту и желаемой высоте; во время въезда — со сдвигом от панели задач.
    /// Размер ставит GPUI (`window.resize`, логические пиксели): внешнее Win32-изменение размера
    /// GPUI-viewport не меняет (проверено трассой). Позицию Win32 двигает по фактическому внешнему размеру.
    fn layout(&self, window: &mut Window) {
        let Some(s) = &self.spot else { return };
        let w = (WIDTH * s.scale).round() as i32;
        let gap = (placement::GAP * s.scale).round() as i32;
        let (mut x, mut y, h) =
            placement::place(s.anchor, s.work, s.edge, (w, (self.want_h * s.scale).ceil() as i32), gap);
        if let Some(start) = self.slide {
            let t = (start.elapsed().as_secs_f32() / SLIDE_SECS).min(1.0);
            let off = ((1.0 - anvil_gpui::motion::ease_out(t)) * SLIDE_PX * s.scale).round() as i32;
            match s.edge {
                Edge::Bottom => y += off,
                Edge::Top => y -= off,
                Edge::Left => x -= off,
                Edge::Right => x += off,
            }
        }
        window.resize(anvil_gpui::gpui::size(px(WIDTH), px(h as f32 / s.scale)));
        let (ow, oh) = sys::window_rect(self.hwnd).map(|r| (r.right - r.left, r.bottom - r.top)).unwrap_or((w, h));
        if std::env::var_os("KAMERTON_TRACE").is_some() {
            eprintln!(
                "trace: flyout at {x},{y} size {ow}x{oh}, anchor {:?}, edge {:?}, scale {}",
                s.anchor, s.edge, s.scale
            );
        }
        sys::move_to(self.hwnd, x, y, ow, oh);
        self.placed.set(Some([x, y, ow, oh]));
        sys::round_corners(self.hwnd, ow, oh, (sizes::RADIUS_WINDOW * s.scale).round() as i32);
    }

    /// Закрыть: в трее — под плащ и спрятать; отдельный процесс — выйти.
    fn close(&mut self, window: &mut Window) {
        if self.mixer {
            self.save_mixer_rect();
            window.remove_window();
            return;
        }
        if self.standalone {
            window.remove_window();
            return;
        }
        self.shared.state.store(HIDDEN, Ordering::SeqCst);
        sys::cloak(self.hwnd, true);
        sys::hide(self.hwnd);
        self.shared.ghost.store(false, Ordering::SeqCst);
        self.placed.set(None);
        self.held.clear();
        self.page = Page::Mixer;
        self.from_settings = false;
        self.help = None;
        self.deleting = None;
        self.deleting_app = None;
        self.page_scroll.set_offset(Default::default());
        self.stop_capture();
        self.open_menu = None;
        self.open_dropdown = None;
        self.drag = None;
        self.route_details = None;
        self.route_notice = None;
        self.reveal = false;
        self.root_focus_done = false;
        self.shared.close.store(false, Ordering::SeqCst);
        self.shared.hidden_at.store(sys::now_ms(), Ordering::SeqCst);
    }

    fn save_mixer_rect(&mut self) {
        if std::env::var_os("KAMERTON_SNAP").is_some() {
            return;
        }
        if let Some(r) = sys::window_rect(self.hwnd) {
            let mut st = Settings::load();
            st.mixer_rect = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
            st.save_mixer();
        }
    }

    /// Запрос закрытия окна платформой (Alt+F4, крестик окна микшера, `WM_CLOSE` из трея).
    /// `true` — закрыть по-настоящему; `false` — только спрятать (трей).
    pub fn on_close_requested(&mut self, window: &mut Window) -> bool {
        if self.mixer {
            self.save_mixer_rect();
            return true;
        }
        if self.standalone || self.shared.exiting.load(Ordering::SeqCst) {
            return true;
        }
        self.close(window);
        false
    }

    /// Обработать просьбы из `Shared` (пробуждение ворот или начало кадра).
    fn process_shared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Медиа-клавиша из хука (P0-2 ревью): записать сразу, не ждать следующего нажатия.
        if self.capture.is_some() {
            let pressed = self.media_press.lock().unwrap().take();
            if let Some(c) = pressed {
                let slot = self.capture.clone().expect("capture checked");
                self.store_combo(slot, Some(c));
                cx.notify();
            }
        }
        if self.mixer {
            return;
        }
        // Открытие (pending) — как в egui-версии: место, въезд, первый кадр под плащом.
        let opening = self.shared.pending.lock().unwrap().take();
        if let Some((anchor, by_click)) = opening {
            self.shared.reload_visibility();
            self.control.refresh_routes();
            self.end_osd();
            self.spot = Some(Spot::at(anchor));
            self.by_click = by_click;
            self.was_focused = false;
            self.frames = 0;
            self.reveal = true;
            self.root_focus_done = false;
            let animate = self.shared.settings.lock().unwrap().animate;
            self.slide = (animate && anvil_gpui::motion::animations_enabled()).then(Instant::now);
            if let Ok(s) = self.control.snapshot() {
                let vis = self.shared.visible(&s);
                self.want_h = if self.page != Page::Mixer {
                    *self.page_measure.borrow()
                } else {
                    content_height(&vis, self.shared.expanded())
                };
            }
            self.layout(window);
            cx.notify();
            return;
        }
        if self.shared.close.load(Ordering::SeqCst) && self.shared.state.load(Ordering::SeqCst) == OPEN {
            // Закрытие по просьбе трея делает кадр (close в render) — здесь только будим.
            cx.notify();
        }
    }

    /// После отрисованного кадра: снять плащ, взять фокус, отметить открыто.
    /// Вызывается из `on_next_frame`, зарегистрированного в рендере.
    fn after_frame(&mut self) {
        if !self.started {
            self.started = true;
            if !self.standalone && self.shared.state.load(Ordering::SeqCst) == HIDDEN {
                sys::hide(self.hwnd);
            }
        }
        if self.osd_reveal {
            self.osd_reveal = false;
            sys::cloak(self.hwnd, false);
        }
        if self.reveal {
            self.reveal = false;
            if !self.shared.ghost.load(Ordering::SeqCst) {
                sys::cloak(self.hwnd, false);
            }
            if std::env::var_os("KAMERTON_TRACE").is_some() {
                eprintln!("trace: revealed at {} ms", sys::now_ms() % 100_000);
            }
            if self.by_click {
                sys::activate(self.hwnd);
            }
            self.shared.state.store(OPEN, Ordering::SeqCst);
        }
    }

    /// Плашка закончилась: спрятать окно под плащ.
    fn hide_osd(&mut self) {
        self.end_osd();
        *self.shared.osd.lock().unwrap() = None;
        if self.shared.state.compare_exchange(OSD, HIDDEN, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            sys::cloak(self.hwnd, true);
            sys::hide(self.hwnd);
        }
    }

    /// Окно больше не плашка (она закончилась или открывают окно микшера): снова берёт фокус от щелчка.
    fn end_osd(&mut self) {
        if self.osd_at.take().is_some() {
            sys::set_no_activate(self.hwnd, false);
        }
        self.osd_reveal = false;
    }

    /// Отдельный процесс подхватывает изменения из трея при возврате фокуса.
    fn follow_mixer_settings(&mut self, focused: bool) {
        if focused && !self.had_focus {
            self.control.refresh_routes();
            let settings = Settings::load();
            let color = settings.tray_color;
            *self.shared.settings.lock().unwrap() = settings;
            if self.icon_color != Some(color) {
                sys::set_window_icon(self.hwnd, color);
                self.icon_color = Some(color);
            }
        }
        self.had_focus = focused;
    }

    /// Иконка программы из exe как GPUI-картинка; кэш по пути. `None` — значка нет.
    fn icon_for(&mut self, app: &AudioApp) -> Option<Arc<RenderImage>> {
        let path = app.path.clone()?;
        self.icons
            .entry(path.clone())
            .or_insert_with(|| {
                let (w, h, rgba) = icons::exe_icon(&path)?;
                render_image_from_rgba(w as u32, h as u32, &rgba)
            })
            .clone()
    }

    /// Запись сочетания: обычный захват (трей снимает свои сочетания, пока `capturing`).
    fn stop_capture(&mut self) {
        self.transfer = None;
        self.media_press.lock().unwrap().take();
        self.shared.hotkey_edit.lock().unwrap().error = None;
        if self.capture.take().is_some() {
            self.shared.capturing.store(false, Ordering::SeqCst);
            self.stop_media_hook();
            crate::tray::reload_hotkeys();
        }
    }

    fn start_capture(&mut self, slot: Slot) {
        self.transfer = None;
        self.deleting_app = None;
        let mut edit = self.shared.hotkey_edit.lock().unwrap();
        if edit.pending.is_none() {
            edit.error = None;
            self.media_press.lock().unwrap().take();
            self.capture = Some(slot);
            if !self.shared.capturing.swap(true, Ordering::SeqCst) {
                crate::tray::reload_hotkeys();
            }
            drop(edit);
            self.start_media_hook();
        }
    }

    /// Низкоуровневый хук клавиатуры только на время записи: медиа-клавиши GPUI не отдаёт.
    fn start_media_hook(&mut self) {
        if self.hook_thread.is_some() {
            return;
        }
        self.hook_stop.store(false, Ordering::SeqCst);
        let stop = Arc::clone(&self.hook_stop);
        let cell = Arc::clone(&self.media_press);
        let gate = Arc::clone(&self.gate);
        self.hook_thread = Some(std::thread::spawn(move || media_hook_loop(stop, cell, gate)));
    }

    fn stop_media_hook(&mut self) {
        self.hook_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.hook_thread.take() {
            let _ = h.join();
        }
    }

    /// Записать (или убрать) сочетание ячейки в настройки.
    fn store_combo(&mut self, slot: Slot, new: Option<Combo>) {
        if self.shared.hotkey_edit.lock().unwrap().pending.is_some() {
            return;
        }
        self.capture = None;
        self.media_press.lock().unwrap().take();
        self.shared.capturing.store(false, Ordering::SeqCst);
        self.stop_media_hook();
        self.transfer = new.and_then(|combo| slot.transfer(&self.shared.settings.lock().unwrap(), combo));
        if self.transfer.is_some() {
            self.page_scroll.set_offset(Default::default());
            // После захвата вернуть прежние регистрации, пока пользователь решает.
            self.shared.hotkey_edit.lock().unwrap().error = None;
            crate::tray::reload_hotkeys();
            self.shared.request_repaint();
            return;
        }
        self.submit_hotkey(Request::Assign(slot, new));
    }

    fn submit_hotkey(&mut self, request: Request) {
        let mut edit = self.shared.hotkey_edit.lock().unwrap();
        edit.error = None;
        if self.standalone {
            let mut s = self.shared.settings.lock().unwrap();
            match request.apply(&mut s, |_| true) {
                Ok(_) => s.save(),
                Err(e) => edit.error = Some(e),
            }
        } else {
            edit.pending = Some(request);
            drop(edit);
            crate::tray::reload_hotkeys();
            self.shared.request_repaint();
            return;
        }
        drop(edit);
        self.shared.request_repaint();
    }

    /// Нажатие во время записи: Esc — отмена, Backspace/Delete — убрать, годное — записать.
    fn capture_key(&mut self, key: &str, ctrl: bool, alt: bool, shift: bool) {
        let Some(slot) = self.capture.clone() else { return };
        let lower = key.to_ascii_lowercase();
        if lower == "escape" {
            self.stop_capture();
            return;
        }
        if (lower == "backspace" || lower == "delete") && !ctrl && !alt && !shift {
            self.store_combo(slot, None);
            return;
        }
        match Combo::from_press(key, ctrl, alt, shift) {
            Some(c) => self.store_combo(slot, Some(c)),
            None => {
                let pressed = self.media_press.lock().unwrap().take();
                if let Some(c) = pressed {
                    self.store_combo(slot, Some(c));
                } else {
                    self.shared.hotkey_edit.lock().unwrap().error = Some(Conflict::Invalid);
                }
            }
        }
    }
}

/// Поток хука медиа-клавиш: сообщение-цикл с `WH_KEYBOARD_LL` до флага остановки.
/// Нажатие медиа-клавиши: модификаторы — `GetAsyncKeyState`, сочетание — в общий канал + ворота.
fn media_hook_loop(stop: Arc<AtomicBool>, cell: Arc<Mutex<Option<Combo>>>, gate: Arc<Gate>) {
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, PM_REMOVE, PeekMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    // Канал в колбэк хука — статикой процесса (хук один, на время записи).
    static CELL: Mutex<Option<Arc<Mutex<Option<Combo>>>>> = Mutex::new(None);
    static GATE: Mutex<Option<Arc<Gate>>> = Mutex::new(None);

    extern "system" fn hook_proc(
        code: i32,
        wparam: windows::Win32::Foundation::WPARAM,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        unsafe {
            if code == 0 && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
                let info = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::KBDLLHOOKSTRUCT);
                if let Some(media) = crate::hotkeys::Media::from_vk(info.vkCode) {
                    use windows::Win32::UI::Input::KeyboardAndMouse::{
                        GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
                    };
                    let key_down = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
                        (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0
                    };
                    if let Some(c) = crate::hotkeys::Combo::from_media(
                        media,
                        key_down(VK_CONTROL),
                        key_down(VK_MENU),
                        key_down(VK_SHIFT),
                    ) {
                        if let Ok(guard) = CELL.lock()
                            && let Some(cell) = guard.as_ref()
                        {
                            *cell.lock().unwrap() = Some(c);
                        }
                        if let Ok(guard) = GATE.lock()
                            && let Some(g) = guard.as_ref()
                        {
                            g.open();
                        }
                    }
                }
            }
            CallNextHookEx(None, code, wparam, lparam)
        }
    }

    *CELL.lock().unwrap() = Some(cell);
    *GATE.lock().unwrap() = Some(Arc::clone(&gate));
    unsafe {
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(HINSTANCE::default()), 0) else {
            return;
        };
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while !stop.load(Ordering::SeqCst) {
            // Peek с короткой паузой: флаг остановки замечается и без нажатий.
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if stop.load(Ordering::SeqCst) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let _ = UnhookWindowsHookEx(hook);
    }
    *CELL.lock().unwrap() = None;
    *GATE.lock().unwrap() = None;
}

/// RGBA → `RenderImage` GPUI (платформа хранит BGRA — каналы R и B меняются местами, как в наборе).
fn render_image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Arc<RenderImage>> {
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let mut bgra = rgba.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

fn font_ui(size: f32) -> anvil_gpui::gpui::Font {
    typography::Role::new(size).font()
}

fn font_semibold(size: f32) -> anvil_gpui::gpui::Font {
    typography::semibold(size).font()
}

fn font_mono(size: f32) -> anvil_gpui::gpui::Font {
    typography::Role::mono(size).font()
}

/// Значение баланса словами (−1 … 1): «Центр», «Л 20», «П 35».
fn balance_text(b: f32) -> String {
    let n = (b.abs() * 100.0).round() as u32;
    if n == 0 {
        T::BalanceCenter.get().to_string()
    } else {
        format!("{} {n}", if b < 0.0 { T::BalanceL.get() } else { T::BalanceR.get() })
    }
}

/// Имя программы в окне: «Системные звуки» — на языке окна; без имени — «Неизвестная программа».
fn app_name(a: &AudioApp) -> String {
    if a.system {
        T::SystemSounds.get().to_string()
    } else if a.name.is_empty() {
        T::UnknownApp.get().to_string()
    } else {
        a.name.clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Device(String),
    App(String),
}

impl Source {
    fn hidden(&self, settings: &Settings) -> bool {
        match self {
            Self::Device(id) => settings.hidden_devices.contains(id),
            Self::App(exe) => settings.hidden_apps.contains(exe),
        }
    }

    fn set_hidden(&self, settings: &mut Settings, hide: bool) {
        let (keys, key) = match self {
            Self::Device(id) => (&mut settings.hidden_devices, id),
            Self::App(exe) => (&mut settings.hidden_apps, exe),
        };
        if hide {
            keys.insert(key.clone());
        } else {
            keys.remove(key);
        }
    }
}

/// Одна строка на программу, даже если звук идёт сразу на несколько устройств.
fn source_groups(all: &Snapshot, st: &Settings) -> Vec<(T, Vec<(Source, String)>)> {
    let mut groups = Vec::new();
    for (flow, title) in [(Flow::Render, T::OutputDevices), (Flow::Capture, T::InputDevices)] {
        let rows = of_flow(all, flow).into_iter().map(|d| (Source::Device(d.id.clone()), d.name.clone())).collect();
        groups.push((title, rows));
    }
    let mut seen = BTreeSet::new();
    let mut apps = Vec::new();
    for app in all.devices.iter().flat_map(shown_apps) {
        if seen.insert(&app.key.exe) {
            apps.push((Source::App(app.key.exe.clone()), app_name(app)));
        }
    }
    for exe in &st.hidden_apps {
        if seen.insert(exe) {
            let name =
                if exe == "system" { T::SystemSounds.get() } else { exe.rsplit(['\\', '/']).next().unwrap_or(exe) };
            apps.push((Source::App(exe.clone()), name.to_string()));
        }
    }
    apps.sort_by_cached_key(|(_, name)| name.to_lowercase());
    groups.push((T::TabApps, apps));
    let disconnected = st
        .hidden_devices
        .iter()
        .filter(|id| !all.devices.iter().any(|d| &d.id == *id))
        .map(|id| (Source::Device(id.clone()), id.clone()))
        .collect();
    groups.push((T::NotConnected, disconnected));
    groups.retain(|(_, rows)| !rows.is_empty());
    groups
}

/// Сначала активные сеансы, затем известные программы без текущего сеанса.
fn app_choices(snapshot: &Snapshot, s: &Settings) -> Vec<(String, String)> {
    let mut apps = rules::running_apps(snapshot);
    let mut seen: BTreeSet<_> = apps.iter().map(|(exe, _)| exe.clone()).collect();
    for exe in s
        .rules
        .iter()
        .map(|r| &r.app)
        .chain(s.app_hotkeys.keys().map(|(_, exe)| exe))
        .chain(&s.hotkey_apps)
        .chain(s.limit_apps.keys())
        .chain(&s.duck_apps)
        .chain(s.app_routes.keys())
        .chain(s.input_routes.keys())
        .chain(s.memory.keys())
    {
        if !exe.is_empty()
            && exe != "system"
            && !exe.starts_with("pid:")
            && !s.hidden_apps.contains(exe)
            && seen.insert(exe.clone())
        {
            apps.push((exe.clone(), exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_string()));
        }
    }
    apps
}

/// Убираем общее описание, только если короткая подпись однозначна.
fn route_label(name: &str, devices: &[Device], flow: Flow) -> String {
    fn compact(s: &str) -> &str {
        let inner = s.strip_suffix(')').and_then(|s| s.split_once(" (")).map_or(s, |(_, v)| v);
        let model = inner.strip_suffix(" Stereo").unwrap_or(inner);
        if model.chars().any(|c| c.is_ascii_digit()) { model } else { s }
    }
    let others = || devices.iter().filter(|d| d.flow == flow && d.name != name);
    let short = compact(name);
    let label = if others().any(|d| compact(&d.name) == short) { name } else { short };
    let chars: Vec<_> = label.chars().collect();
    if chars.len() <= 14 {
        return label.to_string();
    }
    // Оставляем различающий фрагмент даже перед одинаковым длинным суффиксом.
    let common =
        others().map(|d| label.chars().zip(d.name.chars()).take_while(|(a, b)| a == b).count()).max().unwrap_or(0);
    if common > 6 && common < chars.len() - 7 {
        return format!("…{}…", chars[common - 5..common + 7].iter().collect::<String>());
    }
    format!("{}…{}", chars[..6].iter().collect::<String>(), chars[chars.len() - 7..].iter().collect::<String>())
}

fn key_id(k: &AppKey) -> String {
    format!("{}␟{}", k.device, k.exe)
}

fn action_text(a: Action) -> &'static str {
    match a {
        Action::Open => T::ActOpen.get(),
        Action::Louder => T::ActLouder.get(),
        Action::Quieter => T::ActQuieter.get(),
        Action::Mute => T::Mute.get(),
        Action::NextOutput => T::ActNext.get(),
        Action::PrevOutput => T::ActPrev.get(),
        Action::Mixer => T::ActMixer.get(),
    }
}

fn app_action_text(a: AppAction) -> &'static str {
    match a {
        AppAction::Louder => T::ActLouder.get(),
        AppAction::Quieter => T::ActQuieter.get(),
        AppAction::Mute => T::Mute.get(),
    }
}

impl FlyoutView {
    /// Задачи вида один раз: ворота пробуждения (главный поток) и таймер перерисовки открытого окна.
    fn ensure_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks_started {
            return;
        }
        self.tasks_started = true;
        let gate = Arc::clone(&self.gate);
        let gate_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                gate.wait().await;
                if this.update_in(cx, |view, window, cx| view.process_shared(window, cx)).is_err() {
                    break;
                }
            }
        });
        let shared = Arc::clone(&self.shared);
        let timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                // В покое трея (HIDDEN) главный поток не будим вовсе (L-01).
                if matches!(shared.state.load(Ordering::SeqCst), OPEN | OPENING | OSD)
                    && this.update(cx, |_view, cx| cx.notify()).is_err()
                {
                    break;
                }
            }
        });
        self.tasks.push(gate_task);
        self.tasks.push(timer);
    }

    fn on_activation(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        let focused = window.is_window_active();
        if self.mixer {
            self.follow_mixer_settings(focused);
            return;
        }
        if focused {
            if self.by_click {
                self.was_focused = true;
            }
        } else if self.capture.is_some() {
            // Потеря фокуса окном во время записи сочетания отменяет запись (как Focused(false) в egui).
            self.stop_capture();
        } else if self.by_click
            && self.was_focused
            && self.shared.state.load(Ordering::SeqCst) == OPEN
            && self.capture.is_none()
        {
            self.close(window);
        }
    }

    fn on_key(&mut self, event: &anvil_gpui::gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var_os("KAMERTON_TRACE").is_some() {
            eprintln!("trace: on_key key={} held={}", event.keystroke.key, event.is_held);
        }
        if event.is_held && !(self.open_dropdown.is_some() && matches!(event.keystroke.key.as_str(), "up" | "down")) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        if self.route_details.is_some() {
            if matches!(key, "escape" | "enter" | "space") {
                self.route_details = None;
                self.focus_for("root", cx).focus(window, cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // Esc во время перетаскивания отменяет перенос, а не закрывает окно (C-04).
        if let Some(drag) = &mut self.drag
            && key.eq_ignore_ascii_case("escape")
        {
            // До отпускания кнопки движение всё ещё относится к отменённому жесту.
            drag.cancelled = true;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // При открытии мышью фокус может ещё оставаться вне панели.
        if self.open_menu.as_ref().is_some_and(|m| m.state.is_visible()) {
            if key.eq_ignore_ascii_case("escape") {
                if self.open_menu.as_ref().is_some_and(|m| m.state.is_open()) {
                    self.close_menu(window, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        if self.capture.is_some() {
            cx.stop_propagation();
            self.capture_key(key, mods.control, mods.alt, mods.shift);
            cx.notify();
            return;
        }
        if self.open_dropdown.is_some() {
            match key {
                "up" | "down" => self.step_dropdown(key == "down", window, cx),
                "escape" => self.dismiss_dropdown(window, cx),
                "enter" | "space" => {
                    if let Some((id, index)) = self.focused_item(window, cx)
                        && self.open_dropdown.as_ref() == Some(&id)
                        && let Some(data) = self.dropdown_data.get(&id)
                        && index < data.labels.len()
                    {
                        let pick = data.pick.clone();
                        self.dismiss_dropdown(window, cx);
                        pick(self, index, window, cx);
                    } else {
                        self.dismiss_dropdown(window, cx);
                    }
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        if key.eq_ignore_ascii_case("f10")
            && mods.shift
            && !mods.control
            && !mods.alt
            && let Some(Target::App(k)) = self.focused_slider_target(window, cx)
        {
            let pos = self.click_bounds.borrow().get(&format!("app:{}", key_id(&k))).map(|b| b.origin);
            if let Some(pos) = pos {
                self.open_app_menu(&k, pos, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // Enter/Space на сфокусированном своём контроле (dropdown, сегменты, кнопки-строки):
        // kit-виджеты активируются сами, здесь — только зарегистрированные div-контролы.
        if matches!(key, "enter" | "space") && !mods.control && !mods.alt {
            let focused_key = window
                .focused(cx)
                .and_then(|focused| self.focus_map.iter().find(|(_, h)| **h == focused).map(|(k, _)| k.clone()));
            let act = focused_key.as_ref().and_then(|k| self.activators.get(k).cloned());
            if let Some(act) = act {
                cx.stop_propagation();
                act(self, window, cx);
                cx.notify();
                return;
            }
        }
        if key.eq_ignore_ascii_case("escape") && !self.mixer {
            cx.stop_propagation();
            if self.transfer.take().is_some() || self.deleting_app.take().is_some() || self.deleting.take().is_some() {
                cx.notify();
            } else if self.page == Page::Mixer {
                self.close(window);
            } else {
                self.go_back(window, cx);
            }
            return;
        }
        // `M` и `+`/`=`/`-` на сфокусированном ползунке громкости (F-08 эталона).
        if self.drag.is_none() && !mods.control && !mods.alt {
            let is_m = key.eq_ignore_ascii_case("m") && !mods.shift;
            let step_key = matches!(key, "+" | "=" | "-");
            if (is_m || step_key)
                && let Some(target) = self.focused_slider_target(window, cx)
            {
                let snap = self.control.snapshot();
                let cur = snap.as_ref().ok().and_then(|s| match &target {
                    Target::Device(id) => s.devices.iter().find(|d| &d.id == id).map(|d| (d.volume, d.muted)),
                    Target::App(k) => {
                        s.devices.iter().flat_map(|d| &d.apps).find(|a| &a.key == k).map(|a| (a.volume, a.muted))
                    }
                });
                if let Some((vol, muted)) = cur {
                    if is_m {
                        let _ = self.control.set_muted(target, !muted);
                    } else {
                        let delta = if key == "-" { -STEP } else { STEP };
                        self.set_volume(target, model::step(vol, delta));
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Цель сфокусированного ползунка громкости (для клавиш M и +/-).
    fn focused_slider_target(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Target> {
        let focused = window.focused(cx)?;
        let hit = self.focus_map.iter().find(|(_, h)| **h == focused).map(|(k, _)| k.clone())?;
        if !hit.starts_with("slider:") {
            return None;
        }
        self.slider_targets.get(&hit).cloned()
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.drag {
            cx.stop_propagation();
            drag.update(event.position);
            // GPUI захватывает мышь до WM_LBUTTONUP. Служебное движение без
            // флага кнопки во время захвата не должно прерывать перенос.
            if event.pressed_button != Some(MouseButton::Left) && !sys::has_mouse_capture(self.hwnd) {
                if std::env::var_os("KAMERTON_TRACE").is_some() {
                    eprintln!("trace: drag cancelled at {:?}", event.position);
                }
                // Кнопку отпустили вне окна (мыши нет): перенос ОТМЕНЯЕТСЯ, а не завершается
                // по точке повторного входа в окно (кейс C-04: drop мимо = отмена).
                self.drag = None;
            }
            cx.notify();
        }
    }

    /// Завершить перетаскивание в точке `pos`: перенос на устройство под курсором, если оно подходит.
    fn finish_drag_at(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else { return };
        if drag.cancelled {
            cx.notify();
            return;
        }
        drag.update(pos);
        let target = drag_target_at(&self.target_bounds.borrow(), drag.app.flow, &drag.app.key.device, pos);
        if !drag.moved {
            self.route_details = Some(drag.app.key);
        } else if let Some(reason) = drag.app.unavailable {
            self.route_notice = Some((Instant::now(), reason.get().into()));
        } else if let Some(to) =
            target.filter(|id| self.all.devices.iter().any(|d| d.flow == drag.app.flow && d.id == *id))
        {
            self.move_app(drag.app.key, Some(to));
        }
        cx.notify();
    }

    /// Слушаем захват окна до обработки движения и отпускания ползунками и меню.
    fn drag_events(cx: &Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let scrolling = view.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase.capture() && scrolling.upgrade().is_some_and(|v| v.read(cx).drag.is_some()) {
                        cx.stop_propagation();
                    }
                });
                let moving = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture() {
                        let _ = moving.update(cx, |this, cx| this.on_mouse_move(event, window, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        let _ = view.update(cx, |this, cx| {
                            if this.drag.is_some() {
                                cx.stop_propagation();
                                let size = window.viewport_size();
                                let p = event.position;
                                if p.x >= px(0.) && p.y >= px(0.) && p.x < size.width && p.y < size.height {
                                    this.finish_drag_at(p, cx);
                                } else {
                                    this.drag = None;
                                    cx.notify();
                                }
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && !self.dragging_sliders.is_empty() {
            self.dragging_sliders.clear();
            sys::beep();
        }
    }

    fn move_app(&mut self, key: AppKey, to: Option<String>) {
        if let Some(demo) = &mut self.demo {
            if move_demo(demo, &key, to.as_deref()) && std::env::var_os("KAMERTON_TRACE").is_some() {
                eprintln!("trace: demo drop {} -> {}", key.exe, to.as_deref().unwrap_or("default"));
            }
            return;
        }
        let exe = key.exe.clone();
        let Some(flow) = self.all.devices.iter().find(|d| d.id == key.device).map(|d| d.flow) else { return };
        if let Err(err) = self.control.move_app(key, to.clone()) {
            eprintln!("route: {err}");
            self.route_notice = Some((Instant::now(), T::RouteFailed.get().into()));
            return;
        }
        let name = self
            .all
            .devices
            .iter()
            .find(|d| Some(&d.id) == to.as_ref())
            .map_or_else(|| T::AsSystem.get().to_owned(), |d| route_label(&d.name, &self.all.devices, d.flow));
        self.route_notice = Some((Instant::now(), format!("{}: {name}", T::RouteSaved.get())));
        if !exe.starts_with("pid:") {
            let mut st = self.shared.settings.lock().unwrap();
            if self.mixer {
                *st = Settings::load();
            } else {
                st.reload_mixer();
            }
            let routes = if flow == Flow::Capture { &mut st.input_routes } else { &mut st.app_routes };
            match to {
                Some(dev) => {
                    routes.insert(exe, dev);
                }
                None => {
                    routes.remove(&exe);
                }
            }
            st.save_mixer();
        }
    }

    /// Число громкости — моно 12.5, `weak` (серое у беззвучного), по правому краю, ширина 34.
    fn number_div(&self, palette: Palette, v: f32, muted: bool) -> AnyElement {
        div()
            .w(px(NUMBER_W))
            .flex_none()
            .text_right()
            .font(font_mono(12.5))
            .text_size(px(12.5))
            .text_color(if muted { palette.faint } else { palette.weak })
            .child(format!("{}", model::percent(v)))
            .into_any_element()
    }

    /// Кнопка «без звука»: динамик 17 в кнопке 30.
    fn mute_button(
        &mut self,
        palette: Palette,
        key: &str,
        target: Target,
        level: f32,
        muted: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("mute-{key}"));
        let hint: SharedString = if muted { T::Unmute.get().to_string() } else { T::Mute.get().to_string() }.into();
        let focus = self.focus_map.entry(format!("mute:{key}")).or_insert_with(|| tab_stop_handle(cx)).clone();
        self.register_activation(&format!("mute:{key}"), {
            let t = target.clone();
            move |this, _w, cx| {
                this.toggle_mute_target(&t);
                cx.notify();
            }
        });
        let color = if muted { palette.warning } else { palette.weak };
        div()
            .id(ElementId::Name(id))
            .w(px(BUTTON))
            .h(px(BUTTON))
            .flex_none()
            .rounded(px(sizes::RADIUS_CONTROL))
            .cursor(CursorStyle::PointingHand)
            .track_focus(&focus)
            .role(anvil_gpui::gpui::Role::Button)
            .aria_label(hint.clone())
            .tooltip(tip(hint))
            .hover(|s| s.bg(palette.hover))
            .flex()
            .items_center()
            .justify_center()
            .child(icons::speaker(17.0, color.into(), level, muted))
            .on_click(cx.listener(move |this, _event: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                this.toggle_mute_target(&target);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Переключить «без звука» цели по свежему снимку.
    fn toggle_mute_target(&mut self, target: &Target) {
        if self.drag.is_some() {
            return;
        }
        if self.demo.is_some() {
            if std::env::var_os("KAMERTON_TRACE").is_some() {
                eprintln!("trace: demo mute");
            }
            return;
        }
        let snap = self.control.snapshot();
        let muted = snap
            .as_ref()
            .ok()
            .and_then(|s| match target {
                Target::Device(id) => s.devices.iter().find(|d| &d.id == id).map(|d| d.muted),
                Target::App(k) => s.devices.iter().flat_map(|d| &d.apps).find(|a| &a.key == k).map(|a| a.muted),
            })
            .unwrap_or(false);
        let _ = self.control.set_muted(target.clone(), !muted);
    }

    /// Ползунок громкости 0..1 (квадратичная шкала по настройке) с полоской уровня.
    #[allow(clippy::too_many_arguments)]
    fn volume_slider(
        &mut self,
        palette: Palette,
        key: &str,
        name: &str,
        target: Target,
        value: f32,
        muted: bool,
        peak: f32,
        width: f32,
        log: bool,
        beep_on_release: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = self.shown_value(&target, value);
        let focus_key = format!("slider:{key}");
        let focus = self.focus_map.entry(focus_key.clone()).or_insert_with(|| tab_stop_handle(cx)).clone();
        self.slider_targets.insert(focus_key, target.clone());
        let state = self.slider_state(key);
        if beep_on_release && state.is_dragging() && !self.dragging_sliders.iter().any(|k| k == key) {
            self.dragging_sliders.push(key.to_string());
        }
        Slider::at(
            palette,
            ElementId::Name(SharedString::from(format!("slider-{key}"))),
            SharedString::from(name.to_string()),
            shown,
            0.0..=1.0,
        )
        .quadratic(log)
        .step(STEP)
        .page(0.10)
        .level(if muted { 0.0 } else { peak })
        .dimmed(muted)
        .width(width)
        .focus(focus)
        .state(state)
        .on_change(cx, move |this, v, _w, cx| {
            this.set_volume(target.clone(), v);
            cx.notify();
        })
        .into_any_element()
    }
}

impl FlyoutView {
    /// Запомнить границы части строки прошлого кадра (для защиты щелчка по строке).
    fn capture_bounds(&self, key: String) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let store = Rc::clone(&self.click_bounds);
        move |bounds, _w, _cx| {
            if let Some(b) = bounds.first() {
                store.borrow_mut().insert(key.clone(), *b);
            }
        }
    }

    /// Цель перетаскивания: границы блока устройства.
    fn capture_target(&self, id: String, flow: Flow) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let store = Rc::clone(&self.target_bounds);
        move |bounds, window, _cx| {
            if let Some(b) = bounds.first() {
                let clipped = b.intersect(&window.content_mask().bounds);
                if clipped.size.width <= px(0.) || clipped.size.height <= px(0.) {
                    return;
                }
                let mut v = store.borrow_mut();
                if !v.iter().any(|(i, f, bb)| *i == id && *f == flow && *bb == clipped) {
                    v.push((id.clone(), flow, clipped));
                }
            }
        }
    }

    /// Щелчок по строке пришёлся не по ползунку/кнопке (их границы прошлого кадра).
    fn row_click_ok(&self, keys: &[String], pos: Point<Pixels>) -> bool {
        let store = self.click_bounds.borrow();
        !keys.iter().any(|k| store.get(k).is_some_and(|b: &Bounds<Pixels>| b.contains(&pos)))
    }

    fn section_title(&self, palette: Palette, text: &str) -> impl IntoElement {
        div()
            .h(px(HEADER_ROW))
            .flex_none()
            .px(px(PAD_X))
            .flex()
            .items_center()
            .font(font_semibold(14.0))
            .text_size(px(14.0))
            .text_color(palette.text)
            .child(text.to_string())
    }

    fn divider_row(&self, palette: Palette) -> impl IntoElement {
        div()
            .h(px(DIVIDER))
            .flex_none()
            .px(px(PAD_X))
            .flex()
            .items_center()
            .child(div().w_full().h(px(1.0)).bg(palette.border))
    }

    fn note_row(&self, palette: Palette, text: &str) -> impl IntoElement {
        div()
            .h(px(EMPTY_ROW))
            .flex_none()
            .flex()
            .items_center()
            .font(font_ui(13.0))
            .text_size(px(13.0))
            .text_color(palette.weak)
            .child(text.to_string())
    }

    /// Строка устройства в списке всплывающего окна.
    fn device_item(
        &mut self,
        palette: Palette,
        d: &Device,
        peak: f32,
        log: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = Target::Device(d.id.clone());
        let shown = self.shown_value(&target, d.volume);
        let slider_key = format!("dev:{}", d.id);
        let slider_name = d.name.clone();
        let slider = self.volume_slider(
            palette,
            &slider_key,
            &slider_name,
            target.clone(),
            d.volume,
            d.muted,
            peak,
            227.0,
            log,
            true,
            cx,
        );
        let mute = self.mute_button(palette, &format!("devmute:{}", d.id), target.clone(), shown, d.muted, cx);
        let kind = icons::device_kind(&d.name, d.flow == Flow::Capture);
        let dev_id = d.id.clone();
        let is_default = d.is_default;
        let slider_bounds_key = format!("slider:slider-{slider_key}");
        let mute_bounds_key = format!("mute:devmute:{}", d.id);
        let row = div()
            .id(ElementId::Name(SharedString::from(format!("devitem-{}", d.id))))
            .relative()
            .h(px(ITEM_ROW))
            .rounded(px(sizes::RADIUS_CONTROL))
            .cursor(CursorStyle::PointingHand)
            .when(is_default, |this| this.bg(palette.raised))
            .hover(|s| s.bg(palette.raised))
            .px(px(ITEM_PAD))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(ICON)).h(px(ICON)).flex_none().child(icons::device(ICON, palette.text.into(), kind)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .font(if is_default { font_semibold(14.0) } else { font_ui(14.0) })
                            .text_size(px(14.0))
                            .text_color(palette.text)
                            .child(
                                div()
                                    .id(ElementId::Name(SharedString::from(format!("devname-{}", d.id))))
                                    .truncate()
                                    .tooltip(tip(d.name.clone()))
                                    .child(d.name.clone()),
                            ),
                    )
                    .child(
                        div().on_children_prepainted(self.capture_bounds(slider_bounds_key)).ml(px(-7.0)).child(slider),
                    ),
            )
            .child(self.number_div(palette, shown, d.muted))
            .child(div().on_children_prepainted(self.capture_bounds(mute_bounds_key)).child(mute))
            .on_click(cx.listener({
                let dev_id = dev_id.clone();
                move |this, event: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                    let keys = [format!("slider:slider-dev:{dev_id}"), format!("mute:devmute:{dev_id}")];
                    if !is_default && this.row_click_ok(&keys, event.position()) {
                        let _ = this.control.set_default(&dev_id, Roles::All);
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let dev_id = dev_id.clone();
                    move |this, event: &MouseDownEvent, _w, cx| {
                        this.open_device_menu(&dev_id, event.position, cx);
                    }
                }),
            );
        let row = if is_default {
            row.child(
                div()
                    .absolute()
                    .left(px(1.5))
                    .top(px((ITEM_ROW - 16.0) / 2.0))
                    .w(px(3.0))
                    .h(px(16.0))
                    .rounded(px(2.0))
                    .bg(palette.accent),
            )
            .into_any_element()
        } else {
            row.into_any_element()
        };
        div().on_children_prepainted(self.capture_target(d.id.clone(), d.flow)).child(row).into_any_element()
    }

    /// Строка программы. `dest` — устройство не по умолчанию (подпись «→ устройство»);
    /// `silent` — её устройство «без звука».
    #[allow(clippy::too_many_arguments)]
    fn app_row(
        &mut self,
        palette: Palette,
        a: &AudioApp,
        flow: Flow,
        snapshot: &Snapshot,
        peak: f32,
        dest: Option<&str>,
        silent: bool,
        log: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = key_id(&a.key);
        let expandable = dest.is_some() && !self.mixer;
        let forced = std::env::var_os("KAMERTON_EXPAND").is_some();
        let progress = {
            let entry = self.expand_progress.entry(key.clone()).or_insert(0.0);
            if forced {
                *entry = 1.0;
            }
            *entry
        };
        let eased = if expandable { anvil_gpui::motion::ease_out(progress) } else { 0.0 };
        let extra = APP_EXTRA * eased;
        self.row_extra_next += extra;
        let quiet = a.muted || silent;
        let name = app_name(a);
        let name_color = if quiet { palette.weak } else { palette.text };
        let sub: Option<String> = match dest {
            Some(dest) => Some(format!("→ {dest}")),
            None if !a.system && a.name.is_empty() => a.pids.first().map(|pid| format!("PID {pid}")),
            None => None,
        };
        // Значок программы (или системный/запасной).
        let image = if a.system { None } else { self.icon_for(a) };
        let mut icon_el = Self::app_icon(palette, image.clone(), a.system).mt(px(13.0));
        let target = Target::App(a.key.clone());
        let shown = self.shown_value(&target, a.volume);
        let slider_key = format!("app:{key}");
        let slider_name = dest.map_or_else(|| name.clone(), |d| format!("{name} → {d}"));
        let slider = self.volume_slider(
            palette,
            &slider_key,
            &slider_name,
            target.clone(),
            a.volume,
            quiet,
            peak,
            228.0,
            log,
            false,
            cx,
        );
        let mute = self.mute_button(palette, &format!("appmute:{key}"), target.clone(), shown, a.muted, cx);

        // Имя и подпись.
        let mut name_line = div().h(px(18.0)).flex().flex_row().items_center().gap(px(6.0)).min_w(px(0.0));
        let mut name_div = div().font(font_ui(14.0)).text_size(px(14.0)).text_color(name_color).child(
            div()
                .id(ElementId::Name(SharedString::from(format!("appname-{key}"))))
                .when(self.route_details.is_none() && self.drag.is_none(), |el| el.tooltip(tip(name.clone())))
                .truncate()
                .child(name.clone()),
        );
        if sub.is_some() {
            name_div = name_div.flex_none().max_w(px(110.0));
        } else {
            name_div = name_div.flex_1().min_w(px(0.0));
        }
        name_line = name_line.child(name_div);
        if let Some(sub_text) = &sub {
            let mut sub_div = div()
                .id(ElementId::Name(SharedString::from(format!("appsub-{key}"))))
                .flex_1()
                .min_w(px(0.0))
                .font(font_ui(11.5))
                .text_size(px(11.5))
                .when(self.route_details.is_none() && self.drag.is_none(), |el| el.tooltip(tip(sub_text.clone())))
                .child(div().truncate().child(
                    dest.map_or_else(|| sub_text.clone(), |d| format!("→ {}", route_label(d, &snapshot.devices, flow))),
                ));
            if expandable {
                let mut c = palette.weak;
                c.a *= 1.0 - eased;
                sub_div = sub_div.text_color(c);
            } else {
                sub_div = sub_div.text_color(palette.weak);
            }
            name_line = name_line.child(sub_div);
        }
        let mut name_col = div().flex_1().min_w(px(0.0)).flex().flex_col().pt(px(6.0)).child(name_line);
        if expandable && eased > 0.0 {
            let mut c = palette.text;
            c.a *= eased;
            name_col = name_col.child(
                div()
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .font(font_ui(11.5))
                    .text_size(px(11.5))
                    .text_color(c)
                    .child(div().truncate().child(sub.clone().unwrap_or_default())),
            );
        }

        // Название заканчивается выше дорожки, значок — левее неё.
        name_col = name_col.h(px(26.0 + extra));
        let unavailable = drag_unavailable(snapshot, a, flow);
        if !a.system {
            let drag_app = DragApp { key: a.key.clone(), name: name.clone(), image, flow, unavailable };
            let handle = |el: anvil_gpui::gpui::Div| {
                let app = drag_app.clone();
                el.cursor(if unavailable.is_none() { CursorStyle::OpenHand } else { CursorStyle::PointingHand })
                    .capture_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, _w, cx| {
                        if event.button != MouseButton::Left {
                            return;
                        }
                        cx.stop_propagation();
                        this.route_notice = None;
                        this.drag = Some(DragState::new(app.clone(), event.position));
                        cx.notify();
                    }))
            };
            icon_el = handle(icon_el);
            name_col = handle(name_col);
        }
        let handle = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .right(px(BUTTON + NUMBER_W + 16.0))
            .flex()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .child(icon_el)
            .child(name_col);
        let mut row = div()
            .id(ElementId::Name(SharedString::from(format!("approw-{key}"))))
            .relative()
            .h(px(APP_ROW + extra))
            .rounded(px(sizes::RADIUS_CONTROL))
            .when(eased > 0.0 && expandable, |this| {
                let mut c = palette.hover;
                c.a *= eased;
                this.bg(c)
            })
            // Рамка на отдельном слое за содержимым не меняет размеры и области нажатия.
            .when(unavailable.is_none() && self.drag.is_none() && self.route_details.is_none(), |row| {
                row.group("movable-app").child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .bottom(px(0.))
                        .left(px(-6.))
                        .right(px(-6.))
                        .rounded(px(sizes::RADIUS_CONTROL))
                        .group_hover("movable-app", |s| s.border_1().border_color(palette.accent)),
                )
            })
            .child(handle)
            .child(
                div()
                    .absolute()
                    .left(px(27.0))
                    .top(px(27.0 + extra))
                    .on_children_prepainted(self.capture_bounds(slider_key))
                    .child(slider),
            )
            .child(div().absolute().right(px(BUTTON + 8.0)).top(px(17.0)).child(self.number_div(palette, shown, quiet)))
            .child(div().absolute().right(px(0.0)).top(px(10.0)).child(mute));
        if !a.system {
            let app_key = a.key.clone();
            row = row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                    this.open_app_menu(&app_key, event.position, w, cx);
                }),
            );
        }
        row.into_any_element()
    }

    /// Полоса «основное устройство без звука»: его программ не слышно; «Включить» снимает «без звука».
    fn muted_banner(&mut self, palette: Palette, d: &Device, cx: &mut Context<Self>) -> AnyElement {
        let capture = d.flow == Flow::Capture;
        let (title, sub) = if capture { (T::MicMuted, T::MicSilent) } else { (T::DefaultMuted, T::AppsSilent) };
        let mut edge = palette.warning;
        edge.a *= 0.35;
        let dev_id = d.id.clone();
        let unmute_focus = self.focus_for(&format!("unmute:{dev_id}"), cx);
        self.register_activation(&format!("unmute:{dev_id}"), {
            let id = dev_id.clone();
            move |this, _w, cx| {
                let _ = this.control.set_muted(Target::Device(id.clone()), false);
                cx.notify();
            }
        });
        div()
            .h(px(MUTED_ROW))
            .flex_none()
            .px(px(PAD_X))
            .pt(px(2.0))
            .pb(px(6.0))
            .child(
                div()
                    .w_full()
                    .h_full()
                    .rounded(px(sizes::RADIUS_CONTROL))
                    .bg(palette.soft(palette.warning))
                    .border_1()
                    .border_color(edge)
                    .px(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(if capture {
                        icons::device(16.0, palette.warning.into(), DeviceKind::Mic).into_any_element()
                    } else {
                        icons::speaker(16.0, palette.warning.into(), 0.0, true).into_any_element()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font(font_semibold(13.0))
                                    .text_size(px(13.0))
                                    .text_color(palette.text)
                                    .child(div().truncate().child(title.get().to_string())),
                            )
                            .child(
                                div()
                                    .font(font_ui(12.0))
                                    .text_size(px(12.0))
                                    .text_color(palette.weak)
                                    .child(div().truncate().child(sub.get().to_string())),
                            ),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(SharedString::from(format!("unmute-{dev_id}"))))
                            .track_focus(&unmute_focus)
                            .role(anvil_gpui::gpui::Role::Button)
                            .aria_label(T::TurnOn.get().to_string())
                            .h(px(28.0))
                            .px(px(10.0))
                            .flex_none()
                            .rounded(px(sizes::RADIUS_CONTROL))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(palette.hover))
                            .flex()
                            .items_center()
                            .font(font_semibold(13.0))
                            .text_size(px(13.0))
                            .text_color(palette.accent_text)
                            .child(T::TurnOn.get().to_string())
                            .on_click(cx.listener(move |this, _e: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                                let _ = this.control.set_muted(Target::Device(dev_id.clone()), false);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// Раздел направления всплывающего окна: заголовок, устройства, черта, заголовок программ, полоса, программы.
    #[allow(clippy::too_many_arguments)]
    fn section(
        &mut self,
        palette: Palette,
        devs: &[&Device],
        title: &str,
        peaks: &HashMap<Target, f32>,
        snapshot: &Snapshot,
        output: bool,
        log: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut col = div().flex().flex_col();
        col = col.child(self.section_title(palette, title));
        let mut list = div().flex().flex_col().gap(px(ITEM_GAP)).px(px(INSET));
        for d in devs {
            let peak = peaks.get(&Target::Device(d.id.clone())).copied().unwrap_or(0.0);
            list = list.child(self.device_item(palette, d, peak, log, cx));
        }
        col = col.child(list);
        col = col.child(self.divider_row(palette));
        let apps = mixer_apps(devs);
        let show_help = output && apps.iter().any(|(_, a)| !a.system);
        col = col.child(
            div()
                .h(px(MIXER_HEADER))
                .flex_none()
                .px(px(PAD_X))
                .flex()
                .items_center()
                .font(font_semibold(14.0))
                .text_size(px(14.0))
                .text_color(palette.text)
                .child((if output { T::VolumeMixer } else { T::RecordingApps }).get().to_string())
                .when(show_help, |row| row.child(self.info_button(palette, "mixer-help", T::VolumeMixer.get(), cx))),
        );
        if show_help && self.help == Some("mixer-help") {
            let height = if snapshot.can_route { 72.0 } else { 40.0 };
            self.row_extra_next += height;
            col = col.child(
                div()
                    .px(px(PAD_X))
                    .h(px(height))
                    .flex_none()
                    .child(Self::help_text(palette, T::MixerHelp))
                    .when(snapshot.can_route, |el| el.child(Self::help_text(palette, T::RouteHelp))),
            );
        }
        if let Some(d) = default_muted(devs) {
            let d = d.clone();
            col = col.child(self.muted_banner(palette, &d, cx));
        }
        let mut app_list = div().flex().flex_col().px(px(PAD_X));
        if apps.is_empty() {
            app_list = app_list.child(
                div()
                    .px(px(0.0))
                    .child(self.note_row(palette, if output { T::NoApps.get() } else { T::NoRecordingApps.get() })),
            );
        }
        for (d, a) in apps {
            let peak = peaks.get(&Target::App(a.key.clone())).copied().unwrap_or(0.0);
            let dest = (!a.system).then(|| assigned_device(a, &self.all.devices, d.flow).unwrap_or(d).name.clone());
            app_list =
                app_list.child(self.app_row(palette, a, d.flow, snapshot, peak, dest.as_deref(), d.muted, log, cx));
        }
        col.child(app_list).into_any_element()
    }

    /// Полоса внизу всплывающего окна.
    fn footer(&mut self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let expanded = self.shared.expanded();
        let gear_focus = self.focus_for("footer-gear", cx);
        let layers_focus = self.focus_for("footer-layers", cx);
        let toggle_focus = self.focus_for("footer-toggle", cx);
        let more_focus = self.focus_for("footer-more-settings", cx);
        self.register_activation("footer-more-settings", |_this, _w, _cx| {
            sys::open("ms-settings:sound");
        });
        div()
            .h(px(FOOTER))
            .flex_none()
            .border_t_1()
            .border_color(palette.border)
            .px(px(PAD_X))
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .id("kamerton-more-settings")
                    .track_focus(&more_focus)
                    .role(anvil_gpui::gpui::Role::Button)
                    .aria_label(T::MoreSettings.get().to_string())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .font(font_ui(13.0))
                    .text_size(px(13.0))
                    .text_color(palette.text)
                    .hover(|s| s.text_color(palette.accent_text))
                    .child(T::MoreSettings.get().to_string())
                    .child(Icon::External.element(px(12.0), palette.weak))
                    .on_click(cx.listener(|_this, _e: &anvil_gpui::gpui::ClickEvent, _w, _cx| {
                        sys::open("ms-settings:sound");
                    })),
            )
            .child(div().flex_1())
            .child(
                IconButton::new(palette, "kamerton-footer-layers", Icon::Layers, T::Profiles.get())
                    .focus(layers_focus)
                    .tooltip(T::Profiles.get().to_string())
                    .on_click(cx, |this, w, cx| {
                        this.page = Page::Profiles;
                        this.focus_for("root", cx).focus(w, cx);
                        cx.notify();
                    }),
            )
            .child(
                IconButton::new(palette, "kamerton-footer-gear", Icon::Gear, T::Settings.get())
                    .focus(gear_focus)
                    .tooltip(T::Settings.get().to_string())
                    .on_click(cx, |this, w, cx| {
                        this.page = Page::Settings;
                        this.focus_for("root", cx).focus(w, cx);
                        this.focus_app = None;
                        cx.notify();
                    }),
            )
            .child(div().w(px(9.0)).flex().justify_center().child(div().w(px(1.0)).h(px(18.0)).bg(palette.border)))
            .child(self.inputs_toggle(palette, expanded, toggle_focus, cx))
            .into_any_element()
    }

    /// Переключить развёрнутость устройств ввода (клик и Enter/Space — одно ядро).
    fn toggle_inputs(&mut self) {
        let mut s = self.shared.settings.lock().unwrap();
        s.expanded = !s.expanded;
        s.save();
    }

    fn inputs_toggle(
        &mut self,
        palette: Palette,
        expanded: bool,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.register_activation("footer-toggle", |this, _w, cx| {
            this.toggle_inputs();
            cx.notify();
        });
        let hint = if expanded { T::HideInputs.get() } else { T::ShowInputs.get() };
        div()
            .id("kamerton-inputs-toggle")
            .w(px(TOGGLE_W))
            .h(px(BUTTON))
            .flex_none()
            .rounded(px(sizes::RADIUS_CONTROL))
            .cursor(CursorStyle::PointingHand)
            .track_focus(&focus)
            .role(anvil_gpui::gpui::Role::Button)
            .aria_label(hint.to_string())
            .tooltip(tip(hint.to_string()))
            .when(expanded, |this| this.bg(palette.raised))
            .hover(|s| s.bg(palette.hover))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(icons::device(
                16.0,
                if expanded { palette.text.into() } else { palette.weak.into() },
                DeviceKind::Mic,
            ))
            .child(
                (if expanded { Icon::ChevronUp } else { Icon::ArrowDown })
                    .element(px(14.0), if expanded { palette.text } else { palette.weak }),
            )
            .on_click(cx.listener(|this, _e: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                this.toggle_inputs();
                cx.notify();
            }))
    }
}

/// Цель ползунка процентов на страницах.
#[derive(Clone)]
enum PercentTarget {
    LimitDevice,
    NightLimit,
    DuckLevel,
    LimitApp(String),
    RuleVolume(usize),
    NewAppVolume,
}

/// Вид сегмента на выбор: ничего, образец значка трея, точка цвета.
#[derive(Clone, Copy)]
enum SegmentGlyph {
    Tray(TrayIcon, IconColor),
    Dot(IconColor),
}

impl FlyoutView {
    fn focus_next(&mut self, _: &anvil_gpui::FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.route_details.is_some() {
            return;
        }
        if self.open_dropdown.is_some() {
            self.step_dropdown(true, window, cx);
            return;
        }
        window.focus_next(cx);
        cx.notify();
    }

    fn focus_prev(&mut self, _: &anvil_gpui::FocusPrev, window: &mut Window, cx: &mut Context<Self>) {
        if self.route_details.is_some() {
            return;
        }
        if self.open_dropdown.is_some() {
            self.step_dropdown(false, window, cx);
            return;
        }
        window.focus_prev(cx);
        cx.notify();
    }

    // ── Меню строк ──────────────────────────────────────────────────────────

    fn open_device_menu(&mut self, dev_id: &str, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = self.all.devices.iter().find(|d| d.id == dev_id) else { return };
        let data = MenuData {
            hotkeys: false,
            key: dev_id.to_string(),
            is_default: d.is_default,
            is_comm: d.is_comm,
            muted: d.muted,
            app_key: None,
            pinned: None,
            can_route: true,
            devices: Vec::new(),
        };
        self.make_menu(MenuKind::Device, data, pos, cx);
    }

    fn open_app_menu(&mut self, app_key: &AppKey, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.shared.visible(&self.all);
        let snap = &visible;
        let Some(d) = snap.devices.iter().find(|d| d.id == app_key.device) else { return };
        let Some(a) = d.apps.iter().find(|a| &a.key == app_key) else { return };
        if a.system {
            return;
        }
        let data = MenuData {
            hotkeys: !self.mixer && !a.key.exe.starts_with("pid:"),
            key: format!("{}␟{}", a.key.exe, a.key.device),
            is_default: false,
            is_comm: false,
            muted: a.muted,
            app_key: Some(a.key.clone()),
            pinned: a.pinned.clone(),
            can_route: snap.can_route,
            devices: d.flow_devices(snap),
        };
        self.make_menu(MenuKind::App, data, pos, cx);
        let trigger = self.focus_for(&format!("slider:app:{}", key_id(app_key)), cx);
        self.open_menu.as_mut().unwrap().state.bind_trigger_focus(trigger);
        // После обработки нажатия GPUI может вернуть фокус строке. Ставим его
        // в меню, когда панель и её пункты уже вошли в дерево фокуса.
        let view = cx.entity().downgrade();
        let keyboard = window.last_input_was_keyboard();
        window.on_next_frame(move |window, cx| {
            let _ = view.update(cx, |this, cx| {
                let Some(menu) = this.open_menu.as_ref().filter(|m| m.state.is_open()) else { return };
                if keyboard {
                    let entries = menu_entries(crate::contrast::palette(cx, window), &menu.kind, &menu.data);
                    anvil_gpui::focus_edge_item_scrolled(
                        &entries,
                        &menu.focus_items,
                        Some(&menu.state.scroll_handle()),
                        true,
                        window,
                        cx,
                    );
                } else {
                    menu.container.focus(window, cx);
                }
            });
        });
    }

    fn make_menu(&mut self, kind: MenuKind, data: MenuData, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let n = menu_len(&kind, &data);
        let focus_items = (0..n).map(|_| cx.focus_handle()).collect();
        let mut state = MenuState::new();
        state.set_open(true);
        self.open_menu = Some(OpenMenu {
            kind,
            anchor: Bounds { origin: pos, size: anvil_gpui::gpui::size(px(0.0), px(0.0)) },
            state,
            focus_items,
            container: cx.focus_handle(),
            data,
        });
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.open_menu {
            m.state.begin_close();
            if self.page == Page::Mixer {
                m.state.return_focus(window, cx);
            } else {
                self.focus_for("root", cx).focus(window, cx);
            }
        }
        self.schedule_finish(cx);
        cx.notify();
    }

    fn activate_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.open_menu else { return };
        let kind = menu.kind.clone();
        let data = menu.data.clone();
        match kind {
            MenuKind::Device => match index {
                0 => {
                    let _ = self.control.set_default(&data.key, Roles::All);
                }
                1 => {
                    let _ = self.control.set_default(&data.key, Roles::Communications);
                }
                3 => {
                    let _ = self.control.set_muted(Target::Device(data.key.clone()), !data.muted);
                }
                4 => {
                    self.set_hidden(&Source::Device(data.key.clone()), true);
                }
                _ => {}
            },
            MenuKind::App => {
                let key = data.app_key.clone();
                let mut idx = 1usize; // 0 — заголовок раздела
                let mut action: Option<MenuAction> = None;
                if !data.can_route {
                    idx += 1; // недоступный перенос
                } else {
                    if idx == index {
                        action = Some(MenuAction::Move(None));
                    }
                    idx += 1;
                    for (id, _) in &data.devices {
                        if idx == index {
                            action = Some(MenuAction::Move(Some(id.clone())));
                        }
                        idx += 1;
                    }
                }
                idx += 1; // черта
                if idx == index
                    && let Some(k) = &key
                {
                    return self.activate_app_mute(k, data.muted, window, cx);
                }
                idx += 1;
                if data.hotkeys {
                    if idx == index
                        && let Some(k) = &key
                    {
                        self.page = Page::Hotkeys;
                        self.hotkeys_tab = HotkeyTab::Apps;
                        self.focus_app = Some(k.exe.clone());
                        self.page_scroll.scroll_to_bottom();
                    }
                    idx += 1;
                }
                if idx == index
                    && let Some(k) = &key
                {
                    self.set_hidden(&Source::App(k.exe.clone()), true);
                }
                if let Some(MenuAction::Move(to)) = action
                    && let Some(k) = &key
                {
                    self.move_app(k.clone(), to);
                }
            }
        }
        self.close_menu(window, cx);
    }

    fn activate_app_mute(&mut self, key: &AppKey, muted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.control.set_muted(Target::App(key.clone()), !muted);
        self.close_menu(window, cx);
    }

    fn menu_overlay(&mut self, palette: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = &self.open_menu else { return div().into_any_element() };
        if !menu.state.is_visible() {
            return div().into_any_element();
        }
        let entries = menu_entries(palette, &menu.kind, &menu.data);
        if menu.focus_items.len() != entries.len() {
            self.open_menu.as_mut().unwrap().focus_items = (0..entries.len()).map(|_| cx.focus_handle()).collect();
        }
        let menu = self.open_menu.as_ref().unwrap();
        let mut root = div().absolute().inset_0().occlude();
        if menu.state.is_open() {
            root = root.child(
                MenuScrim::new("kamerton-row-scrim").on_dismiss(cx, |this, window, cx| this.close_menu(window, cx)),
            );
        }
        let m = self.open_menu.as_ref().unwrap();
        root = root.child(
            Menu::new(palette, "kamerton-row-menu", menu_name(&m.data), entries.clone())
                .open(m.state.is_open())
                .closing(m.state.is_closing())
                .generation(m.state.generation())
                .anchor_bounds(m.state.anchor().or(Some(m.anchor)))
                .align(MenuAlign::Start)
                .width(menu_width(window, 230.0, &entries))
                .scroll_handle(m.state.scroll_handle())
                .focus_handles(m.focus_items.clone())
                .container_focus(m.container.clone())
                .on_activate(cx, |this, index, window, cx| this.activate_menu(index, window, cx))
                .on_close(cx, |this, window, cx| this.close_menu(window, cx)),
        );
        root.into_any_element()
    }

    /// Завершить уход меню по таймеру `LEAVE` (или сразу при «меньше движения»).
    fn schedule_finish(&mut self, cx: &mut Context<Self>) {
        if anvil_gpui::motion::Motion::reduced(cx) {
            if let Some(m) = &mut self.open_menu {
                m.state.finish_close();
            }
            return;
        }
        let menu_gen = self.open_menu.as_ref().map(|m| m.state.generation());
        let delay = anvil_gpui::motion::duration(anvil_gpui::motion::LEAVE);
        let view = cx.entity().downgrade();
        let app = cx.to_async();
        app.spawn(async move |cx| {
            cx.background_executor().timer(delay).await;
            let _ = view.update(cx, |this, cx| {
                if let (Some(m), Some(g)) = (&mut this.open_menu, menu_gen)
                    && m.state.generation() == g
                {
                    m.state.finish_close();
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ── Выпадающий выбор (свой: значения динамические, у kit `Select` — только статические id) ──

    /// Панель открытого списка: выбор, список строк, ручка прокрутки на ключ.
    #[allow(clippy::too_many_arguments)]
    fn dropdown(
        &mut self,
        palette: Palette,
        key: &str,
        name: &str,
        labels: Vec<String>,
        selected: impl Into<Option<usize>>,
        width: f32,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut FlyoutView, usize, &mut Window, &mut Context<FlyoutView>) + 'static,
    ) -> AnyElement {
        let focus = self.focus_for(&format!("dropdown:{key}"), cx);
        self.register_activation(&format!("dropdown:{key}"), {
            let k = key.to_string();
            move |this, w, cx| this.toggle_dropdown(&k, w, cx)
        });
        let selected = selected.into();
        let selected_text = selected.and_then(|i| labels.get(i)).cloned().unwrap_or_else(|| name.to_string());
        self.dropdown_data.insert(key.to_string(), DropdownData { labels, selected, pick: Rc::new(on_pick) });
        let field = div()
            .id(ElementId::Name(SharedString::from(format!("dropdown-{key}"))))
            .w(px(width))
            .h(px(30.0))
            .flex_none()
            .rounded(px(sizes::RADIUS_CONTROL))
            .bg(palette.field)
            .border_1()
            .border_color(palette.border_strong)
            .focus(move |s| s.border_color(palette.accent))
            .cursor(CursorStyle::PointingHand)
            .track_focus(&focus)
            .role(anvil_gpui::gpui::Role::Button)
            .aria_label(SharedString::from(if selected.is_some() {
                format!("{name}: {selected_text}")
            } else {
                selected_text.clone()
            }))
            .px(px(12.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .font(font_ui(13.0))
            .text_size(px(13.0))
            .text_color(palette.text)
            .child(div().flex_1().min_w(px(0.0)).child(div().truncate().child(selected_text)))
            .child(Icon::ArrowDown.element(px(14.0), palette.weak))
            .on_click(cx.listener({
                let key_owned = key.to_string();
                move |this, _e: &anvil_gpui::gpui::ClickEvent, w, cx| {
                    this.toggle_dropdown(&key_owned, w, cx);
                }
            }));
        div().on_children_prepainted(self.capture_bounds(format!("dropdown:{key}"))).child(field).into_any_element()
    }

    fn focused_item(&self, window: &Window, cx: &App) -> Option<(String, usize)> {
        let focus = window.focused(cx)?;
        let (key, _) = self.focus_map.iter().find(|(_, h)| **h == focus)?;
        let (id, index) = parse_dd_item_focus_key(key)?;
        Some((id.to_string(), index))
    }

    fn dismiss_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.open_dropdown.take() {
            self.focus_for(&format!("dropdown:{key}"), cx).focus(window, cx);
            cx.notify();
        }
    }

    fn step_dropdown(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.open_dropdown.clone() else { return };
        let Some(data) = self.dropdown_data.get(&key) else { return };
        let current =
            self.focused_item(window, cx).filter(|(id, _)| id == &key).map_or(data.selected.unwrap_or(0), |(_, i)| i);
        let Some(i) = dropdown_step(current, data.labels.len(), down) else { return };
        self.focus_for(&dd_item_focus_key(&key, i), cx).focus(window, cx);
        let handle = self.dropdown_scrolls.entry(key).or_default();
        handle.scroll_to_item(i);
        cx.notify();
    }

    /// Открыть/закрыть список поля (клик и Enter/Space — одно ядро).
    fn toggle_dropdown(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.capture.is_some() {
            self.stop_capture();
        }
        self.deleting_app = None;
        self.deleting = None;
        if self.open_dropdown.as_deref() == Some(key) {
            self.dismiss_dropdown(window, cx);
        } else if let Some(d) = self.dropdown_data.get(key)
            && !d.labels.is_empty()
        {
            self.open_dropdown = Some(key.to_string());
            let i = d.selected.unwrap_or(0).min(d.labels.len() - 1);
            self.dropdown_scrolls.entry(key.to_string()).or_default().scroll_to_item(i);
            self.focus_for(&dd_item_focus_key(key, i), cx).focus(window, cx);
        }
        cx.notify();
    }

    fn dropdown_overlay(&mut self, palette: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(open_key) = self.open_dropdown.clone() else { return div().into_any_element() };
        let Some(data) = self.dropdown_data.get(&open_key) else { return div().into_any_element() };
        let Some(anchor) = self.click_bounds.borrow().get(&format!("dropdown:{open_key}")).copied() else {
            return div().into_any_element();
        };
        let labels = data.labels.clone();
        let selected = data.selected;
        let pick: PickHandler = Rc::clone(&data.pick);
        let n = labels.len();
        let panel_h = ((n as f32) * 30.0 + 10.0).min(300.0);
        let viewport_h = f32::from(window.viewport_size().height);
        let mut top = f32::from(anchor.bottom()) + 4.0;
        if top + panel_h > viewport_h - 4.0 {
            top = (f32::from(anchor.top()) - panel_h - 4.0).max(4.0);
        }
        let handle = self.dropdown_scrolls.entry(open_key.clone()).or_default().clone();
        let mut list = div()
            .id(ElementId::Name(SharedString::from(format!("dropdown-list-{open_key}"))))
            .max_h(px(300.0))
            .overflow_y_scroll()
            .track_scroll(&handle)
            .flex()
            .flex_col()
            .py(px(5.0));
        for (i, label) in labels.iter().enumerate() {
            let is_sel = Some(i) == selected;
            let pick_c = Rc::clone(&pick);
            let item_focus = self.focus_for(&dd_item_focus_key(&open_key, i), cx);
            list = list.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("dropdown-item-{open_key}-{i}"))))
                    .h(px(30.0))
                    .flex_none()
                    .px(px(12.0))
                    .rounded(px(sizes::RADIUS_CONTROL - 1.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(palette.popup_hover))
                    .focus(move |s| s.bg(palette.popup_hover).border_1().border_color(palette.accent))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .font(font_ui(13.0))
                    .text_size(px(13.0))
                    .text_color(palette.text)
                    .child(div().w(px(16.0)).flex_none().child(if is_sel {
                        Icon::Check.element(px(16.0), palette.text).into_any_element()
                    } else {
                        div().into_any_element()
                    }))
                    .child(div().flex_1().min_w(px(0.0)).child(div().truncate().child(label.clone())))
                    .track_focus(&item_focus)
                    .role(anvil_gpui::gpui::Role::Button)
                    .aria_label(label.clone())
                    .on_click(cx.listener(move |this, _e: &anvil_gpui::gpui::ClickEvent, window, cx| {
                        this.dismiss_dropdown(window, cx);
                        pick_c(this, i, window, cx);
                        cx.notify();
                    })),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .child(MenuScrim::new("kamerton-dropdown-scrim").on_dismiss(cx, Self::dismiss_dropdown))
            .child(
                div()
                    .absolute()
                    .occlude()
                    .left(anchor.origin.x)
                    .top(px(top))
                    .w(px(f32::from(anchor.size.width)))
                    .rounded(px(sizes::RADIUS_CONTROL + 2.0))
                    .bg(palette.popup)
                    .border_1()
                    .border_color(palette.border)
                    .shadow_lg()
                    .child(list),
            )
            .into_any_element()
    }

    // ── Полоса вкладок ──────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn tab_bar(
        &mut self,
        palette: Palette,
        id: &'static str,
        name: &'static str,
        labels: &[&str],
        selected: usize,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut FlyoutView, usize, &mut Window, &mut Context<FlyoutView>) + 'static,
    ) -> AnyElement {
        let handles: Vec<FocusHandle> =
            (0..labels.len()).map(|i| self.focus_for(&format!("{id}-tab{i}"), cx)).collect();
        Tabs::new(palette, id, name, labels.iter().map(|l| TabOption::new(*l).label(*l)).collect(), selected)
            .focus_handles(handles)
            .on_select(cx, move |this, idx, window, cx| on_select(this, idx, window, cx))
            .into_any_element()
    }

    // ── Сегменты со своими значками ─────────────────────────────────────────

    fn tray_glyph_img(&mut self, kind: TrayIcon, color: IconColor, dark: bool, size_px: u32) -> Arc<RenderImage> {
        let key = format!("tray-{kind:?}-{color:?}-{dark}-{size_px}");
        if let Some(img) = self.tray_glyphs.get(&key) {
            return Arc::clone(img);
        }
        let rgba = match kind {
            TrayIcon::Mark => mark_render::mark(&mark_render::rest(size_px), size_px, color),
            TrayIcon::Speaker => {
                let frame = mark::SpeakerFrame { waves: [1.0; 3], cross: 0.0, thump: 1.0, ripple: None, error: false };
                mark_render::speaker(&frame, size_px, dark, color)
            }
        };
        let made = render_image_from_rgba(size_px, size_px, &rgba).expect("tray glyph rgba");
        self.tray_glyphs.insert(key, Arc::clone(&made));
        made
    }

    #[allow(clippy::too_many_arguments)]
    fn segmented_custom<T: Copy + PartialEq + 'static>(
        &mut self,
        palette: Palette,
        id: &str,
        options: Vec<(T, SegmentGlyph, String)>,
        selected: T,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut FlyoutView, T, &mut Window, &mut Context<FlyoutView>) + 'static,
    ) -> AnyElement {
        let on_pick = Rc::new(on_pick);
        let sel_idx = options.iter().position(|(v, _, _)| *v == selected).unwrap_or(0);
        let seg_w = (SEGMENTED_W - 4.0) / options.len() as f32;
        let mut segments = div().relative().flex().flex_row().px(px(2.0)).py(px(2.0)).w(px(SEGMENTED_W));
        segments = segments
            .rounded(px(sizes::RADIUS_CONTROL + 1.0))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
            .child(
                div()
                    .absolute()
                    .left(px(2.0 + seg_w * sel_idx as f32))
                    .top(px(2.0))
                    .w(px(seg_w))
                    .h(px(26.0))
                    .rounded(px(sizes::RADIUS_CONTROL - 1.0))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.border_strong),
            );
        for (i, (value, glyph, text)) in options.iter().enumerate() {
            let is_sel = *value == selected;
            let text_color = if is_sel { palette.text } else { palette.weak };
            let focus = self.focus_for(&format!("{id}-seg{i}"), cx);
            let glyph_el: AnyElement = match glyph {
                SegmentGlyph::Dot(tint) => {
                    let [r, g, b] = tint.swatch();
                    let dot = anvil_gpui::gpui::rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32);
                    div().w(px(10.0)).h(px(10.0)).flex_none().rounded(px(5.0)).bg(dot).into_any_element()
                }
                SegmentGlyph::Tray(kind, tint) => {
                    let glyph_img = self.tray_glyph_img(*kind, *tint, palette.dark, 48);
                    div()
                        .w(px(16.0))
                        .h(px(16.0))
                        .flex_none()
                        .child(img(glyph_img).w(px(16.0)).h(px(16.0)))
                        .into_any_element()
                }
            };
            let value_c = *value;
            let label = text.clone();
            self.register_activation(&format!("{id}-seg{i}"), {
                let on_pick = Rc::clone(&on_pick);
                move |this, window, cx| {
                    if !is_sel {
                        on_pick(this, value_c, window, cx);
                    }
                }
            });
            segments = segments.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("{id}-seg{i}"))))
                    .flex_1()
                    .h(px(26.0))
                    .rounded(px(sizes::RADIUS_CONTROL - 1.0))
                    .cursor(CursorStyle::PointingHand)
                    .track_focus(&focus)
                    .role(anvil_gpui::gpui::Role::RadioButton)
                    .aria_label(label.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .font(font_ui(13.0))
                    .text_size(px(13.0))
                    .text_color(text_color)
                    .child(glyph_el)
                    .child(label)
                    .on_click(cx.listener({
                        let on_pick = Rc::clone(&on_pick);
                        move |this, _e: &anvil_gpui::gpui::ClickEvent, window, cx| {
                            if !is_sel {
                                on_pick(this, value_c, window, cx);
                            }
                        }
                    })),
            );
        }
        segments.into_any_element()
    }

    // ── Ползунок процентов (страницы) ───────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn percent_slider(
        &mut self,
        palette: Palette,
        key: &str,
        name: &str,
        value: u8,
        lo: u8,
        hi: u8,
        target: PercentTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let v = value as f32 / 100.0;
        let focus = self.focus_for(&format!("slider:{key}"), cx);
        let state = self.slider_state(key);
        let lo_c = lo;
        let hi_c = hi;
        div()
            .h(px(30.0))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .child(
                Slider::at(
                    palette,
                    ElementId::Name(SharedString::from(format!("pct-{key}"))),
                    SharedString::from(name.to_string()),
                    v,
                    0.0..=1.0,
                )
                .step(0.01)
                .page(0.05)
                .width(298.0)
                .focus(focus)
                .state(state)
                .on_change(cx, move |this, val, _w, cx| {
                    this.set_percent(target.clone(), val, lo_c, hi_c);
                    cx.notify();
                }),
            )
            .child(div().font(font_mono(12.5)).text_size(px(12.5)).text_color(palette.weak).child(value.to_string()))
            .into_any_element()
    }

    fn set_percent(&mut self, target: PercentTarget, v: f32, lo: u8, hi: u8) {
        let pct = (model::percent(v) as u8).clamp(lo, hi);
        let mut st = self.shared.settings.lock().unwrap();
        match &target {
            PercentTarget::LimitDevice => st.limit_device = Some(pct),
            PercentTarget::NightLimit => st.night_limit = pct,
            PercentTarget::DuckLevel => st.duck_level = pct,
            PercentTarget::LimitApp(exe) => {
                st.limit_apps.insert(exe.clone(), pct);
            }
            PercentTarget::RuleVolume(i) => {
                if let Some(r) = st.rules.get_mut(*i) {
                    r.volume = Some(pct);
                }
            }
            PercentTarget::NewAppVolume => {
                let on = st.new_app_volume.is_some();
                if on {
                    st.new_app_volume = Some(pct);
                }
            }
        }
        st.save();
        let rules = !matches!(target, PercentTarget::NewAppVolume);
        drop(st);
        if rules {
            crate::tray::refresh();
        }
    }

    // ── Окно микшера (--mixer) ──────────────────────────────────────────────

    fn balance_row(&mut self, palette: Palette, d: &Device, cx: &mut Context<Self>) -> AnyElement {
        let b = d.balance.unwrap_or(0.0);
        let target = Target::Device(format!("balance:{}", d.id));
        let shown01 = self.shown_value(&target, (b + 1.0) / 2.0);
        let shown = shown01 * 2.0 - 1.0;
        let focus = self.focus_for(&format!("slider:balance:{}", d.id), cx);
        let state = self.slider_state(&format!("balance,{}", d.id));
        let dev_id = d.id.clone();
        div()
            .h(px(BALANCE_ROW))
            .flex_none()
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .font(font_ui(12.0))
                            .text_size(px(12.0))
                            .text_color(palette.weak)
                            .child(T::Balance.get().to_string()),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .font(font_ui(12.0))
                            .text_size(px(12.0))
                            .text_color(palette.weak)
                            .child(balance_text(shown)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .w(px(14.0))
                            .flex_none()
                            .font(font_ui(12.0))
                            .text_size(px(12.0))
                            .text_color(palette.weak)
                            .child(T::BalanceL.get().to_string()),
                    )
                    .child(
                        Slider::at(
                            palette,
                            ElementId::Name(SharedString::from(format!("balance-{}", d.id))),
                            SharedString::from(T::Balance.get().to_string()),
                            shown,
                            -1.0..=1.0,
                        )
                        .center()
                        .step(0.04)
                        .page(0.2)
                        .width(242.0)
                        .focus(focus)
                        .state(state)
                        .on_change(cx, move |this, v, _w, cx| {
                            if this.drag.is_some() || this.demo.is_some() {
                                return;
                            }
                            let v = if v.abs() < 0.06 { 0.0 } else { v };
                            this.held
                                .insert(Target::Device(format!("balance:{dev_id}")), ((v + 1.0) / 2.0, Instant::now()));
                            let _ = this.control.set_balance(&dev_id, v);
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(38.0))
                            .flex_none()
                            .pl(px(8.0))
                            .font(font_ui(12.0))
                            .text_size(px(12.0))
                            .text_color(palette.weak)
                            .child(T::BalanceR.get().to_string()),
                    ),
            )
            .into_any_element()
    }

    fn device_row_mixer(
        &mut self,
        palette: Palette,
        d: &Device,
        peak: f32,
        log: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = Target::Device(d.id.clone());
        let shown = self.shown_value(&target, d.volume);
        let slider_key = format!("dev:{}", d.id);
        let slider_name = d.name.clone();
        let slider = self.volume_slider(
            palette,
            &slider_key,
            &slider_name,
            target.clone(),
            d.volume,
            d.muted,
            peak,
            213.0,
            log,
            true,
            cx,
        );
        let mute = self.mute_button(palette, &format!("devmute:{}", d.id), target.clone(), shown, d.muted, cx);
        let kind = icons::device_kind(&d.name, d.flow == Flow::Capture);
        let mut top = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(ICON)).h(px(ICON)).flex_none().child(icons::device(ICON, palette.text.into(), kind)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .font(font_semibold(14.5))
                    .text_size(px(14.5))
                    .text_color(palette.text)
                    .child(
                        div()
                            .id(ElementId::Name(SharedString::from(format!("devrowname-{}", d.id))))
                            .tooltip(tip(d.name.clone()))
                            .truncate()
                            .child(d.name.clone()),
                    ),
            );
        if d.is_default {
            top = top.child(
                div()
                    .h(px(20.0))
                    .flex_none()
                    .px(px(7.0))
                    .rounded(px(10.0))
                    .bg(palette.badge_fill(palette.accent_text))
                    .flex()
                    .items_center()
                    .font(font_semibold(12.0))
                    .text_size(px(12.0))
                    .text_color(palette.accent_text)
                    .child(T::DefaultBadge.get().to_string()),
            );
        }
        let dev_id = d.id.clone();
        let mut row = div()
            .id(ElementId::Name(SharedString::from(format!("devrow-{dev_id}"))))
            .relative()
            .h(px(DEVICE_ROW))
            .child(top)
            .child(div().absolute().left(px(27.0)).top(px(26.0)).child(slider))
            .child(
                div().absolute().right(px(BUTTON + 8.0)).top(px(18.0)).child(self.number_div(palette, shown, d.muted)),
            )
            .child(div().absolute().right(px(0.0)).top(px(11.0)).child(mute));
        if d.is_default {
            row = row.child(
                div()
                    .absolute()
                    .left(px(-14.5))
                    .top(px(4.0))
                    .w(px(3.0))
                    .h(px(16.0))
                    .rounded(px(2.0))
                    .bg(palette.accent),
            );
        }
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _w, cx| {
                this.open_device_menu(&dev_id, event.position, cx);
            }),
        )
        .into_any_element()
    }

    fn mixer_column(
        &mut self,
        palette: Palette,
        d: &Device,
        snapshot: &Snapshot,
        peaks: &HashMap<Target, f32>,
        log: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = div()
            .w(px(MIXER_COLUMN))
            .flex_none()
            .rounded(px(sizes::RADIUS_CARD))
            .bg(palette.card)
            .border_1()
            .border_color(palette.border)
            .p(px(16.0))
            .flex()
            .flex_col();
        let peak = peaks.get(&Target::Device(d.id.clone())).copied().unwrap_or(0.0);
        card = card.child(self.device_row_mixer(palette, d, peak, log, cx));
        if let Some(b) = d.balance {
            let _ = b;
            card = card.child(self.balance_row(palette, d, cx));
        }
        let apps = shown_apps(d);
        if apps.is_empty() {
            card = card.child(
                self.note_row(palette, if d.flow == Flow::Capture { T::NoRecordingApps } else { T::NoApps }.get()),
            );
        }
        for a in apps {
            let peak = peaks.get(&Target::App(a.key.clone())).copied().unwrap_or(0.0);
            let dest = assigned_device(a, &self.all.devices, d.flow)
                .filter(|target| target.id != d.id)
                .map(|d| d.name.clone());
            card = card.child(self.app_row(palette, a, d.flow, snapshot, peak, dest.as_deref(), d.muted, log, cx));
        }
        div().on_children_prepainted(self.capture_target(d.id.clone(), d.flow)).child(card).into_any_element()
    }

    fn mixer_window_render(&mut self, window: &mut Window, cx: &mut Context<Self>, palette: Palette) -> AnyElement {
        let root_focus = self.focus_for("root", cx);
        if !self.root_focus_done {
            self.root_focus_done = true;
            window.focus(&root_focus, cx);
        }
        self.follow_mixer_settings(window.is_window_active());
        let log = self.shared.settings.lock().unwrap().log_scale;
        let Ok(all) = self.control.snapshot() else { return div().size_full().bg(palette.bg).into_any_element() };
        let all = self.demo.clone().unwrap_or(all);
        let snapshot = self.shared.visible(&all);
        self.all = all;
        let peaks: HashMap<Target, f32> = self.control.peaks().into_iter().collect();
        let snapping = std::env::var_os("KAMERTON_SNAP").is_some();

        // Подгонка окна под колонки — по измеренному размеру прошлого кадра.
        // Учитываем рамку и рабочую область, сохраняя режим «поверх всех».
        if !snapping {
            let m = *self.mixer_measure.borrow();
            if m[0] > 0.0 {
                let scale = window.scale_factor();
                let w = (m[0] + 2.0 * MIXER_MARGIN).max(MIXER_MIN[0]);
                let h = (m[1] + 2.0 * MIXER_MARGIN).max(MIXER_MIN[1]);
                let want = [(w * scale).ceil() as i32, (h * scale).ceil() as i32];
                if self.fitted.get() != Some(want) {
                    self.fitted.set(Some(want));
                    let hwnd = self.hwnd;
                    window.on_next_frame(move |_, _| sys::fit_client(hwnd, want, true));
                }
            }
        }
        let measure = Rc::clone(&self.mixer_measure);
        let mut inner = self.mixer_groups(palette, &snapshot, &peaks, log, cx);
        inner = div()
            .on_children_prepainted(move |bounds, _w, _cx| {
                if let Some(b) = bounds.first() {
                    *measure.borrow_mut() = [f32::from(b.size.width), f32::from(b.size.height)];
                }
            })
            .p(px(MIXER_MARGIN))
            .child(inner)
            .into_any_element();
        let root = div()
            .id("kamerton-mixer-root")
            .track_focus(&root_focus)
            .relative()
            .size_full()
            .bg(palette.bg)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::on_key))
            .child(Self::drag_events(cx))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .child(
                div()
                    .id("kamerton-mixer-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .track_scroll(&self.mixer_scroll.clone())
                    .child(inner),
            )
            .child(self.drag_overlay(palette, window))
            .child(self.route_overlay(palette, window, cx))
            .child(self.menu_overlay(palette, window, cx));
        self.frames += 1;
        if snapping && self.frames >= 10 {
            sys::cloak(self.hwnd, false);
            crate::snap::window_png(self.hwnd, &std::env::var("KAMERTON_SNAP").unwrap_or_default());
            self.save_mixer_rect();
            window.remove_window();
        }
        root.into_any_element()
    }

    fn mixer_groups(
        &mut self,
        palette: Palette,
        snapshot: &Snapshot,
        peaks: &HashMap<Target, f32>,
        log: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut groups = div().flex().flex_row().items_start().gap(px(MIXER_GROUP_GAP));
        if snapshot.devices.is_empty() {
            return div()
                .w(px(300.0))
                .child(Self::help_text(
                    palette,
                    if self.all.devices.is_empty() { T::NoSources } else { T::SourcesHidden },
                ))
                .into_any_element();
        }
        for (label, devs) in [(T::Output, outputs(snapshot)), (T::Input, of_flow(snapshot, Flow::Capture))] {
            if devs.is_empty() {
                continue;
            }
            let mut cols = div().flex().flex_row().items_start().gap(px(12.0));
            for d in &devs {
                cols = cols.child(self.mixer_column(palette, d, snapshot, peaks, log, cx));
            }
            groups = groups.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font(font_semibold(11.0))
                            .text_size(px(11.0))
                            .text_color(palette.weak)
                            .child(label.get().to_string()),
                    )
                    .child(cols),
            );
        }
        groups.into_any_element()
    }
}

enum MenuAction {
    Move(Option<String>),
}

fn menu_name(data: &MenuData) -> String {
    match data.app_key {
        Some(_) => T::Device.get().to_string(),
        None => T::Device.get().to_string(),
    }
}

fn menu_len(kind: &MenuKind, data: &MenuData) -> usize {
    match kind {
        MenuKind::Device => 5,
        MenuKind::App => {
            let mut n = 1;
            if data.can_route {
                n += 1 + data.devices.len();
            } else {
                n += 1;
            }
            n += 1; // черта
            n += 1; // без звука
            if data.hotkeys {
                n += 1;
            }
            n += 1; // скрыть
            n
        }
    }
}

fn menu_entries(palette: Palette, kind: &MenuKind, data: &MenuData) -> Vec<MenuEntry> {
    match kind {
        MenuKind::Device => vec![
            MenuEntry::item(MenuItem::check(T::MakeDefault.get().to_string(), data.is_default)),
            MenuEntry::item(MenuItem::check(T::MakeComm.get().to_string(), data.is_comm)),
            MenuEntry::separator(),
            MenuEntry::item(
                MenuItem::new(if data.muted { T::Unmute.get().to_string() } else { T::Mute.get().to_string() })
                    .shortcut("M"),
            ),
            MenuEntry::item(MenuItem::new(T::Hide.get().to_string())),
        ],
        MenuKind::App => {
            let _ = palette;
            let mut v = vec![MenuEntry::item(MenuItem::new(T::Device.get().to_string()).disabled(true))];
            if !data.can_route {
                v.push(MenuEntry::item(MenuItem::new(T::RouteUnavailable.get().to_string()).disabled(true)));
            } else {
                v.push(MenuEntry::item(MenuItem::check(T::AsSystem.get().to_string(), data.pinned.is_none())));
                for (id, name) in &data.devices {
                    v.push(MenuEntry::item(MenuItem::check(name.clone(), data.pinned.as_deref() == Some(id.as_str()))));
                }
            }
            v.push(MenuEntry::separator());
            v.push(MenuEntry::item(
                MenuItem::new(if data.muted { T::Unmute.get().to_string() } else { T::Mute.get().to_string() })
                    .shortcut("M"),
            ));
            if data.hotkeys {
                v.push(MenuEntry::item(MenuItem::new(T::HotkeysMenu.get().to_string()).icon(Icon::Gear)));
            }
            v.push(MenuEntry::item(MenuItem::new(T::Hide.get().to_string())));
            v
        }
    }
}

trait FlowDevices {
    fn flow_devices(&self, snap: &Snapshot) -> Vec<(String, String)>;
}

impl FlowDevices for Device {
    fn flow_devices(&self, snap: &Snapshot) -> Vec<(String, String)> {
        snap.devices.iter().filter(|d| d.flow == self.flow).map(|d| (d.id.clone(), d.name.clone())).collect()
    }
}

impl FlyoutView {
    fn route_overlay(&mut self, palette: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(key) = &self.route_details else { return div().into_any_element() };
        let Some((device, app)) = self
            .all
            .devices
            .iter()
            .find(|d| d.id == key.device)
            .and_then(|d| d.apps.iter().find(|a| a.key == *key).map(|a| (d, a)))
        else {
            self.route_details = None;
            return div().into_any_element();
        };
        let assigned = assigned_device(app, &self.all.devices, device.flow)
            .map(|d| d.name.as_str())
            .unwrap_or_else(|| if app.pinned.is_some() { T::NotConnected.get() } else { T::AsSystem.get() });
        let mut panel = div()
            .id("route-details")
            .occlude()
            .w(px(316.0))
            .max_w_full()
            .max_h((window.viewport_size().height - px(24.)).max(px(60.)))
            .overflow_y_scroll()
            .p(px(12.))
            .rounded(px(sizes::RADIUS_CARD))
            .bg(palette.popup)
            .border_1()
            .border_color(palette.border_strong)
            .shadow_lg()
            .font(font_ui(13.))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(palette.text)
            .child(div().font(font_semibold(14.)).child(app_name(app)));
        for (label, name) in [(T::RouteSession, device.name.as_str()), (T::RouteSaved, assigned)] {
            panel = panel
                .child(div().mt(px(8.)).text_color(palette.weak).child(label.get().to_owned()))
                .child(div().child(name.to_owned()));
        }
        if app.name.is_empty()
            && let Some(pid) = app.pids.first()
        {
            panel = panel.child(div().text_color(palette.weak).child(format!("PID {pid}")));
        }
        let focus = self.focus_for("close-route", cx);
        if !focus.is_focused(window) {
            focus.focus(window, cx);
        }
        let close = Button::ghost_at(palette, "close-route".into(), T::CloseDetails.get().to_owned())
            .focus(focus)
            .on_click(cx, |this, window, cx| {
                this.route_details = None;
                this.focus_for("root", cx).focus(window, cx);
                cx.notify();
            });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                panel
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        this.route_details = None;
                        this.focus_for("root", cx).focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(div().mt(px(8.)).flex().justify_end().child(close)),
            )
            .into_any_element()
    }

    fn app_icon(palette: Palette, image: Option<Arc<RenderImage>>, system: bool) -> anvil_gpui::gpui::Div {
        let icon = div().w(px(ICON)).h(px(ICON)).flex_none();
        if let Some(image) = image {
            return icon.child(img(image).w(px(ICON)).h(px(ICON)));
        }
        icon.rounded(px(sizes::RADIUS_CONTROL)).bg(palette.raised).flex().items_center().justify_center().child(
            if system {
                icons::speaker(16.0, palette.weak.into(), 1.0, false).into_any_element()
            } else {
                Icon::Window.element(px(16.0), palette.weak).into_any_element()
            },
        )
    }

    fn drag_overlay(&self, palette: Palette, window: &Window) -> AnyElement {
        // Новые границы появятся только в prepaint. До этого подсветке нужны
        // те же координаты последнего кадра, по которым обрабатывается отпускание.
        let mut targets = self.target_bounds.borrow_mut();
        let bounds = targets.drain(..);
        let Some(drag) = self.drag.as_ref().filter(|drag| drag.show_preview()) else {
            if let Some((start, text)) = &self.route_notice
                && start.elapsed() < Duration::from_secs(3)
            {
                return div()
                    .absolute()
                    .bottom(px(8.0))
                    .left(px(12.0))
                    .right(px(12.0))
                    .rounded(px(sizes::RADIUS_CONTROL))
                    .bg(palette.raised)
                    .border_1()
                    .border_color(palette.border_strong)
                    .p(px(8.0))
                    .font(font_ui(13.0))
                    .text_size(px(13.0))
                    .text_color(palette.text)
                    .child(div().truncate().child(text.clone()))
                    .into_any_element();
            }
            return div().into_any_element();
        };
        let pos = drag.pos;
        let flow = drag.app.flow;
        let own = &drag.app.key.device;
        let over = drag_target_at(bounds.as_slice(), flow, own, pos);
        let mut out = div().absolute().inset_0().overflow_hidden().occlude();
        for (id, f, bounds) in bounds {
            if f != flow || &id == own {
                continue;
            }
            let hit = over.as_ref() == Some(&id);
            let fill = if hit { palette.soft(palette.accent) } else { palette.soft(palette.weak) };
            let mut cell = div()
                .absolute()
                .left(bounds.origin.x - px(2.0))
                .top(bounds.origin.y - px(2.0))
                .w(bounds.size.width + px(4.0))
                .h(bounds.size.height + px(4.0))
                .rounded(px(sizes::RADIUS_CONTROL))
                .bg(fill);
            if hit {
                cell = cell.border_2().border_color(palette.accent);
            }
            out = out.child(cell);
        }
        let name = drag.app.unavailable.map_or_else(|| drag.app.name.clone(), |reason| reason.get().into());
        let size = window.viewport_size();
        let x = (pos.x - px(ICON / 2.)).min(size.width - px(ICON)).max(px(0.));
        let y = (pos.y - px(ICON / 2.)).min(size.height - px(ICON)).max(px(0.));
        out = out.child(Self::app_icon(palette, drag.app.image.clone(), false).absolute().left(x).top(y).opacity(0.65));
        let room_right = x + px(ICON + 170.) <= size.width;
        let top = (pos.y - px(15.)).min(size.height - px(38.0)).max(px(4.0));
        out = out.child(
            div()
                .absolute()
                .when(room_right, |el| el.left(x + px(ICON + 6.)))
                .when(!room_right, |el| el.right(size.width - x + px(6.)))
                .top(top)
                .max_w(px(160.0))
                .rounded(px(sizes::RADIUS_CONTROL))
                .bg(palette.card)
                .border_1()
                .border_color(palette.border_strong)
                .px(px(10.0))
                .py(px(6.0))
                .font(font_ui(13.0))
                .text_size(px(13.0))
                .text_color(palette.text)
                .child(div().truncate().child(name)),
        );
        out.into_any_element()
    }

    fn osd_render(&mut self, palette: Palette, window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        let Some(info) = self.shared.osd.lock().unwrap().clone() else {
            self.hide_osd();
            return div().size_full().bg(palette.card).into_any_element();
        };
        let now = Instant::now();
        if now >= info.until {
            self.hide_osd();
            return div().size_full().bg(palette.card).into_any_element();
        }
        let h_logical = if info.name.is_some() { OSD_H_NAMED } else { OSD_H };
        let stale = self.osd_at.is_some_and(|p| p.h != (h_logical * p.scale).round() as i32);
        let fresh = self.osd_at.is_none() || stale;
        let place = match self.osd_at.filter(|_| !stale) {
            Some(p) => p,
            None => {
                let spot = Spot::at(info.anchor);
                let s = spot.scale;
                let (w, h) = ((OSD_W * s).round() as i32, (h_logical * s).round() as i32);
                let (x, y) = placement::place_osd(spot.work, spot.edge, (w, h), (OSD_GAP * s).round() as i32);
                let animate = self.shared.settings.lock().unwrap().animate && anvil_gpui::motion::animations_enabled();
                sys::set_no_activate(self.hwnd, true);
                sys::round_corners(self.hwnd, w, h, (sizes::RADIUS_WINDOW * s).round() as i32);
                window.resize(anvil_gpui::gpui::size(px(OSD_W), px(h_logical)));
                let p = OsdPlace { x, y, h, scale: s, edge: spot.edge, slide: animate.then_some(now) };
                self.osd_at = Some(p);
                self.osd_reveal = true;
                p
            }
        };
        let mut off = 0;
        let mut sliding = false;
        if let Some(start) = place.slide {
            let t = (start.elapsed().as_secs_f32() / SLIDE_SECS).min(1.0);
            off = ((1.0 - anvil_gpui::motion::ease_out(t)) * OSD_SLIDE_PX * place.scale).round() as i32;
            if t >= 1.0 {
                self.osd_at = Some(OsdPlace { slide: None, ..place });
            } else {
                sliding = true;
            }
        }
        // GPUI resize из рендера может отложиться/потеряться однажды — повторяем, пока
        // viewport не станет плашечным (как placed-самолечение в layout()).
        // Позицию двигаем без размера: move по устаревшему rect вернул бы огромный размер
        // поверх асинхронного GPUI-resize (проверено трассой viewport).
        let want_osd = anvil_gpui::gpui::size(px(OSD_W), px(h_logical));
        if window.viewport_size() != want_osd {
            window.resize(want_osd);
        }
        if fresh || place.slide.is_some() {
            let dy = if place.edge == Edge::Top { -off } else { off };
            sys::move_only(self.hwnd, place.x, place.y + dy);
        }
        if sliding {
            window.request_animation_frame();
        }
        let log = self.shared.settings.lock().unwrap().log_scale;
        let (fill_c, icon_c, number_c) = if info.muted {
            (palette.faint, palette.warning, palette.faint)
        } else {
            (palette.accent, palette.text, palette.weak)
        };
        let track_w = 146.0;
        let done_w = track_w * model::to_pos(info.volume, log);
        let mut col = div()
            .size_full()
            .rounded(px(sizes::RADIUS_WINDOW))
            .bg(palette.card)
            .border_1()
            .border_color(palette.border_strong)
            .px(px(PAD_X))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.0));
        if let Some(name) = &info.name {
            col = col.child(
                div()
                    .h(px(18.0))
                    .flex_none()
                    .font(font_ui(11.5))
                    .text_size(px(11.5))
                    .text_color(palette.weak)
                    .child(div().truncate().child(name.clone())),
            );
        }
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(icons::speaker(ICON, icon_c.into(), info.volume, info.muted))
                .child(
                    div()
                        .w(px(track_w))
                        .h(px(4.0))
                        .flex_none()
                        .relative()
                        .rounded(px(2.0))
                        .bg(palette.border_strong)
                        .child(
                            div()
                                .absolute()
                                .left(px(0.0))
                                .top(px(0.0))
                                .h(px(4.0))
                                .w(px(done_w.max(0.0)))
                                .rounded(px(2.0))
                                .bg(fill_c),
                        ),
                )
                .child(
                    div()
                        .w(px(NUMBER_W))
                        .flex_none()
                        .text_right()
                        .font(font_mono(12.5))
                        .text_size(px(12.5))
                        .text_color(number_c)
                        .child(format!("{}", (info.volume * 100.0).round() as i32)),
                ),
        );
        col.into_any_element()
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_capture();
        self.deleting_app = None;
        self.page_scroll.set_offset(Default::default());
        self.help = None;
        self.deleting = None;
        self.page = if std::mem::take(&mut self.from_settings) { Page::Settings } else { Page::Mixer };
        self.focus_for("root", cx).focus(window, cx);
        cx.notify();
    }

    fn page_header(&mut self, palette: Palette, title: &str, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.focus_for(&format!("{id}-back"), cx);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                IconButton::new(palette, id, Icon::ArrowLeft, T::Back.get())
                    .focus(focus)
                    .tooltip(T::Back.get().to_string())
                    .on_click(cx, Self::go_back),
            )
            .child(
                div().font(font_semibold(14.5)).text_size(px(14.5)).text_color(palette.text).child(title.to_string()),
            )
            .into_any_element()
    }

    fn section_label_el(&self, palette: Palette, text: &str) -> AnyElement {
        div()
            .font(font_semibold(11.0))
            .text_size(px(11.0))
            .text_color(palette.weak)
            .child(text.to_string())
            .into_any_element()
    }

    fn info_button(&mut self, palette: Palette, id: &'static str, label: &str, cx: &mut Context<Self>) -> AnyElement {
        IconButton::at(palette, ElementId::Name(id.into()), Icon::Info, format!("{}: {label}", T::MoreInfo.get()))
            .tooltip(if self.help == Some(id) { T::Hide.get() } else { T::MoreInfo.get() })
            .focus(self.focus_for(id, cx))
            .on_click(cx, move |this, _w, cx| {
                this.help = (this.help != Some(id)).then_some(id);
                cx.notify();
            })
            .into_any_element()
    }

    fn help_text(palette: Palette, text: T) -> AnyElement {
        div()
            .font(font_ui(12.0))
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(palette.weak)
            .child(text.get().to_string())
            .into_any_element()
    }

    fn switch_row(
        &mut self,
        palette: Palette,
        id: &'static str,
        label: &'static str,
        value: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut FlyoutView, &mut Window, &mut Context<FlyoutView>) + 'static,
    ) -> AnyElement {
        let focus = self.focus_for(id, cx);
        let switch = Switch::new(palette, id, label, value).focus(focus).on_click(cx, on_click);
        let (help_id, help) = match id {
            "kamerton-set-log" => ("scale-help", T::ScaleHelp),
            "kamerton-rule-duck" => ("duck-help", T::DuckHelp),
            _ => return div().py(px(2.0)).child(switch).into_any_element(),
        };
        div()
            .py(px(2.0))
            .child(
                div().relative().child(switch).child(
                    div()
                        .absolute()
                        .right(px(42.0))
                        .top(px(0.0))
                        .occlude()
                        .child(self.info_button(palette, help_id, label, cx)),
                ),
            )
            .when(self.help == Some(help_id), |el| el.child(Self::help_text(palette, help)))
            .into_any_element()
    }

    fn setting_row(&self, palette: Palette, label: &str, control: AnyElement) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .py(px(5.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .font(font_ui(13.5))
                    .text_size(px(13.5))
                    .text_color(palette.text)
                    .child(div().truncate().child(label.to_string())),
            )
            .child(control)
            .into_any_element()
    }

    /// «Поиграть» знаком в «О программе» (клик и Enter/Space — одно ядро).
    fn play_about(&mut self) {
        if anvil_gpui::motion::animations_enabled() {
            let now = self.about.clock.elapsed().as_secs_f64();
            self.about.scene.play(now);
        }
    }

    fn about_mark(
        &mut self,
        palette: Palette,
        color: IconColor,
        size: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = palette;
        let now = self.about.clock.elapsed().as_secs_f64();
        let still = !anvil_gpui::motion::animations_enabled();
        if !self.about.played {
            self.about.played = true;
            self.about.scene.sweep(now);
        }
        let px_size = ((size * scale).round() as u32).max(1);
        let f = self.about.scene.frame(now, still);
        let key = (px_size, color, [(f.l * 1000.0).round() as i32, (f.r * 1000.0).round() as i32]);
        if self.about.shown != Some(key) {
            let rgba = mark_render::mark(&f, px_size, color);
            if let Some(image) = render_image_from_rgba(px_size, px_size, &rgba) {
                self.about.image = Some(image);
                self.about.shown = Some(key);
            }
        }
        let focus = self.focus_for("about-mark", cx);
        self.register_activation("about-mark", |this, _w, cx| {
            this.play_about();
            cx.notify();
        });
        let img_el: AnyElement = match &self.about.image {
            Some(image) => {
                div().w(px(size)).h(px(size)).child(img(Arc::clone(image)).w(px(size)).h(px(size))).into_any_element()
            }
            None => div().w(px(size)).h(px(size)).into_any_element(),
        };
        div()
            .id("kamerton-about-mark")
            .w(px(size))
            .h(px(size))
            .flex_none()
            .rounded(px(sizes::RADIUS_CARD))
            .cursor(CursorStyle::PointingHand)
            .track_focus(&focus)
            .role(anvil_gpui::gpui::Role::Button)
            .aria_label("Kamerton".to_string())
            .child(img_el)
            .on_click(cx.listener(|this, _e: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                this.play_about();
                cx.notify();
            }))
            .into_any_element()
    }

    /// Пропустить эту версию обновления (клик и Enter/Space — одно ядро).
    fn skip_this_version(&mut self, version: &str) {
        {
            let mut st = self.shared.settings.lock().unwrap();
            st.skip_version = Some(version.to_string());
            st.save();
        }
        if let Some(u) = crate::update::get() {
            u.dismiss();
        }
    }

    fn update_status_el(&self, palette: Palette, state: &anvil_update::State) -> AnyElement {
        use anvil_update::State;
        let line = |icon: Option<Icon>, tint: Rgba, text: String, strong: bool| {
            let mut row = div().flex().flex_row().items_center().gap(px(6.0));
            if let Some(icon) = icon {
                row = row.child(icon.element(px(16.0), tint));
            }
            row.child(
                div()
                    .font(if strong { font_semibold(12.5) } else { font_ui(12.5) })
                    .text_size(px(12.5))
                    .text_color(if strong { palette.text } else { palette.weak })
                    .child(text),
            )
            .into_any_element()
        };
        match state {
            State::Idle => div().into_any_element(),
            State::UpToDate => line(Some(Icon::Check), palette.success, T::UpdUpToDate.get().into(), false),
            State::Checking => line(None, palette.weak, T::UpdChecking.get().into(), false),
            State::Available(up) => {
                line(None, palette.accent_text, format!("{} {}", T::UpdAvailable.get(), up.version), true)
            }
            State::Downloading { update, done, total } => {
                let pct = if *total > 0 { (*done as f64 / *total as f64 * 100.0).round() as u32 } else { 0 };
                let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(line(
                        None,
                        palette.weak,
                        format!("{} {} · {pct} %", T::UpdDownloading.get(), update.version),
                        true,
                    ))
                    .child(div().w(px(150.0)).h(px(6.0)).rounded(px(3.0)).bg(palette.raised).child(
                        div().h(px(6.0)).w(px(150.0 * frac.clamp(0.0, 1.0))).rounded(px(3.0)).bg(palette.accent),
                    ))
                    .into_any_element()
            }
            State::Ready { update, .. } => {
                line(Some(Icon::Check), palette.success, format!("{} {}", T::UpdReady.get(), update.version), true)
            }
            State::Failed { .. } => line(Some(Icon::Close), palette.danger, T::UpdFailed.get().into(), false),
        }
    }

    fn about_card(
        &mut self,
        palette: Palette,
        tray_color: IconColor,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use anvil_update::State;
        let updater = crate::update::get();
        let state = updater.map(crate::update::view_state);
        let mut col = div()
            .rounded(px(sizes::RADIUS_CARD))
            .border_1()
            .border_color(palette.border)
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0));
        let mut row = div().flex().flex_row().items_start().gap(px(6.0));
        row = row.child(self.about_mark(palette, tray_color, 44.0, scale, cx));
        let mut left = div().flex_1().min_w(px(0.0)).flex().flex_col().gap(px(2.0));
        left = left.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .font(font_semibold(14.0))
                        .text_size(px(14.0))
                        .text_color(palette.text)
                        .child("Kamerton".to_string()),
                )
                .child(
                    div()
                        .font(font_ui(12.5))
                        .text_size(px(12.5))
                        .text_color(palette.weak)
                        .child(env!("CARGO_PKG_VERSION").to_string()),
                ),
        );
        if let Some(state) = &state {
            left = left.child(self.update_status_el(palette, state));
            if let (Some(u), State::Available(up)) = (updater, state)
                && up.asset.is_some()
            {
                let version = up.version.to_string();
                let skip_focus = self.focus_for("skip-version", cx);
                self.register_activation("skip-version", {
                    let v = version.clone();
                    move |this, _w, cx| {
                        this.skip_this_version(&v);
                        cx.notify();
                    }
                });
                left = left.child(
                    div()
                        .id("kamerton-skip-version")
                        .track_focus(&skip_focus)
                        .role(anvil_gpui::gpui::Role::Button)
                        .aria_label(T::SkipVersion.get().to_string())
                        .font(font_ui(11.5))
                        .text_size(px(11.5))
                        .text_color(palette.weak)
                        .underline()
                        .cursor(CursorStyle::PointingHand)
                        .child(T::SkipVersion.get().to_string())
                        .on_click(cx.listener(move |this, _e: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                            {
                                let mut st = this.shared.settings.lock().unwrap();
                                st.skip_version = Some(version.clone());
                                st.save();
                            }
                            u.dismiss();
                            cx.notify();
                        })),
                );
            }
        }
        row = row.child(left);
        if let (Some(u), Some(state)) = (updater, &state) {
            row = row.child(self.update_buttons(palette, u, state, cx));
        }
        col = col.child(row);
        if let Some(State::Failed { error, .. }) = &state {
            let ru = !crate::texts::english();
            let mut text = anvil_update::errors::describe(error, ru);
            if text.chars().count() > 110 {
                text = text.chars().take(109).collect::<String>() + "…";
            }
            col = col.child(div().font(font_ui(12.0)).text_size(px(12.0)).text_color(palette.weak).child(text));
        }
        if crate::config::portable_dir().is_some() {
            col = col.child(
                div()
                    .font(font_ui(11.5))
                    .text_size(px(11.5))
                    .text_color(palette.weak)
                    .child(T::Portable.get().to_string()),
            );
        }
        col.into_any_element()
    }

    fn update_buttons(
        &mut self,
        palette: Palette,
        u: &'static anvil_update::Updater,
        state: &anvil_update::State,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use anvil_update::State;
        let focus = self.focus_for("update-btn", cx);
        match state {
            State::Available(up) if up.asset.is_some() => div()
                .child(
                    Button::primary(palette, "kamerton-update-btn", T::UpdateNow.get())
                        .focus(focus)
                        .on_click(cx, |_this, _w, _cx| u.install()),
                )
                .into_any_element(),
            State::Ready { .. } => div()
                .child(Button::primary(palette, "kamerton-update-btn", T::RestartNow.get()).focus(focus).on_click(
                    cx,
                    |_this, _w, _cx| {
                        if let Err(e) = crate::update::restart(crate::tray::hwnd()) {
                            eprintln!("update: restart failed: {e}");
                        }
                    },
                ))
                .into_any_element(),
            State::Failed { update, .. } => {
                let has_update = update.is_some();
                div()
                    .child(Button::secondary(palette, "kamerton-update-btn", T::Retry.get()).focus(focus).on_click(
                        cx,
                        move |this, _w, cx| {
                            if has_update {
                                u.install();
                            } else {
                                let st = this.shared.settings.lock().unwrap().clone();
                                crate::update::check_now(&st);
                            }
                            cx.notify();
                        },
                    ))
                    .into_any_element()
            }
            State::Downloading { .. } => div().into_any_element(),
            State::Checking => div()
                .child(Button::secondary(palette, "kamerton-update-btn", T::CheckNow.get()).focus(focus).disabled(true))
                .into_any_element(),
            _ => div()
                .child(Button::secondary(palette, "kamerton-update-btn", T::CheckNow.get()).focus(focus).on_click(
                    cx,
                    |this, _w, cx| {
                        let st = this.shared.settings.lock().unwrap().clone();
                        crate::update::check_now(&st);
                        cx.notify();
                    },
                ))
                .into_any_element(),
        }
    }

    fn nav_tiles(&mut self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tiles: [(Page, &'static str, AnyElement); 3] = [
            (
                Page::Hotkeys,
                T::Hotkeys.get(),
                div().child(Icon::Keyboard.element(px(16.0), palette.weak)).into_any_element(),
            ),
            (Page::Profiles, T::Profiles.get(), Icon::Layers.element(px(16.0), palette.weak).into_any_element()),
            (Page::Rules, T::Rules.get(), icons::rules(16.0, palette.weak.into()).into_any_element()),
        ];
        let mut row = div().flex().flex_row().gap(px(8.0));
        for (i, (page, text, icon)) in tiles.into_iter().enumerate() {
            let id = ["kamerton-nav-hotkeys", "kamerton-nav-profiles", "kamerton-nav-rules"][i];
            let focus = self.focus_for(id, cx);
            self.register_activation(id, move |this, window, cx| this.open_settings_child(page, window, cx));
            row = row.child(
                div()
                    .id(id)
                    .flex_1()
                    .h(px(NAV_TILE))
                    .rounded(px(sizes::RADIUS_CARD))
                    .border_1()
                    .border_color(palette.border)
                    .cursor(CursorStyle::PointingHand)
                    .track_focus(&focus)
                    .role(anvil_gpui::gpui::Role::Button)
                    .aria_label(text.to_string())
                    .tooltip(tip(text.to_string()))
                    .hover(|s| s.bg(palette.hover))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .child(icon)
                    .child(
                        div()
                            .font(font_ui(11.5))
                            .text_size(px(11.5))
                            .text_color(palette.text)
                            .child(div().truncate().child(text.to_string())),
                    )
                    .on_click(cx.listener(move |this, _e: &anvil_gpui::gpui::ClickEvent, w, cx| {
                        this.open_settings_child(page, w, cx);
                    })),
            );
        }
        row.into_any_element()
    }

    fn open_settings_child(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.from_settings = true;
        self.page = page;
        self.help = None;
        self.focus_for("root", cx).focus(window, cx);
        cx.notify();
    }

    fn set_hidden(&self, source: &Source, hide: bool) {
        let mut st = self.shared.settings.lock().unwrap();
        if self.mixer {
            *st = Settings::load();
        } else {
            st.reload_mixer();
        }
        source.set_hidden(&mut st, hide);
        st.save_mixer();
        drop(st);
        self.shared.request_repaint();
    }

    fn source_row(
        &mut self,
        palette: Palette,
        source: Source,
        name: String,
        hidden: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match &source {
            Source::Device(id) => format!("hidden-dev-{id}"),
            Source::App(exe) => format!("hidden-app-{exe}"),
        };
        let label = if hidden { T::Show } else { T::Hide };
        let button = Button::ghost_at(palette, ElementId::Name(id.clone().into()), label.get().to_string())
            .focus(self.focus_for(&id, cx))
            .on_click(cx, move |this, _w, cx| {
                this.set_hidden(&source, !hidden);
                cx.notify();
            });
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .py(px(2.0))
            .flex_none()
            .child(
                div()
                    .id(ElementId::Name(format!("label-{id}").into()))
                    .flex_1()
                    .min_w(px(0.0))
                    .tooltip(tip(name.clone()))
                    .font(font_ui(13.0))
                    .text_size(px(13.0))
                    .text_color(if hidden { palette.weak } else { palette.text })
                    .child(div().truncate().child(name)),
            )
            .child(button)
            .into_any_element()
    }

    fn settings_page(&mut self, palette: Palette, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let st = self.shared.settings.lock().unwrap().clone();
        let mut col = div().flex().flex_col();
        col = col.child(self.page_header(palette, T::Settings.get(), "kamerton-settings-back", cx));
        col = col.child(div().h(px(6.0)).flex_none());
        let tray_color = st.tray_color;
        col = col.child(self.about_card(palette, tray_color, scale, cx));
        col = col.child(div().h(px(8.0)).flex_none());
        col = col.child(self.nav_tiles(palette, cx));
        col = col.child(div().h(px(10.0)).flex_none());
        let tab_idx = match self.settings_tab {
            SettingsTab::Look => 0,
            SettingsTab::Window => 1,
            SettingsTab::System => 2,
            SettingsTab::Hidden => 3,
        };
        col = col.child(self.tab_bar(
            palette,
            "kamerton-settings-tabs",
            T::Settings.get(),
            &[T::TabLook.get(), T::WindowSection.get(), T::TabSystem.get(), T::Hidden.get()],
            tab_idx,
            cx,
            |this, idx, _w, cx| {
                this.settings_tab = match idx {
                    1 => SettingsTab::Window,
                    2 => SettingsTab::System,
                    3 => SettingsTab::Hidden,
                    _ => SettingsTab::Look,
                };
                this.page_scroll.set_offset(Default::default());
                this.help = None;
                cx.notify();
            },
        ));
        col = col.child(div().h(px(6.0)).flex_none());
        let mut body = div().min_h(px(TAB_BODY_H)).flex().flex_col();
        match self.settings_tab {
            SettingsTab::Look => {
                let theme_seg = {
                    let focus: Vec<FocusHandle> =
                        (0..3).map(|i| self.focus_for(&format!("settings-theme-{i}"), cx)).collect();
                    Segmented::new(
                        palette,
                        "kamerton-settings-theme",
                        T::Theme.get(),
                        vec![
                            SegmentedOption::new(ThemePref::System, T::ThemeSystem.get()),
                            SegmentedOption::new(ThemePref::Light, T::ThemeLight.get()),
                            SegmentedOption::new(ThemePref::Dark, T::ThemeDark.get()),
                        ],
                        st.theme,
                    )
                    .full(true)
                    .available_width(SEGMENTED_W)
                    .focus_handles(focus)
                    .on_change(cx, |this, pref, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.theme = pref;
                            s.save();
                        }
                        if !crate::contrast::active() {
                            let kit = theme_choice(pref);
                            anvil_gpui::KitSettings::update(cx, |s| s.theme = kit);
                        }
                        cx.notify();
                    })
                    .into_any_element()
                };
                body = body.child(self.setting_row(palette, T::Theme.get(), theme_seg));
                let lang_seg = {
                    let focus: Vec<FocusHandle> =
                        (0..3).map(|i| self.focus_for(&format!("settings-lang-{i}"), cx)).collect();
                    Segmented::new(
                        palette,
                        "kamerton-settings-lang",
                        T::Language.get(),
                        vec![
                            SegmentedOption::new(LangPref::System, T::ThemeSystem.get()),
                            SegmentedOption::new(LangPref::Ru, "Русский"),
                            SegmentedOption::new(LangPref::En, "English"),
                        ],
                        st.lang,
                    )
                    .full(true)
                    .available_width(SEGMENTED_W)
                    .focus_handles(focus)
                    .on_change(cx, |this, pref, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.lang = pref;
                            s.save();
                        }
                        this.apply_language(pref, cx);
                        cx.notify();
                    })
                    .into_any_element()
                };
                body = body.child(self.setting_row(palette, T::Language.get(), lang_seg));
                let tint = st.tray_color;
                let icon_seg = self.segmented_custom(
                    palette,
                    "settings-trayicon",
                    vec![
                        (TrayIcon::Mark, SegmentGlyph::Tray(TrayIcon::Mark, tint), T::TrayMark.get().to_string()),
                        (
                            TrayIcon::Speaker,
                            SegmentGlyph::Tray(TrayIcon::Speaker, tint),
                            T::TraySpeaker.get().to_string(),
                        ),
                    ],
                    st.tray_icon,
                    cx,
                    |this, v, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.tray_icon = v;
                            s.save();
                        }
                        crate::tray::refresh();
                        cx.notify();
                    },
                );
                body = body.child(self.setting_row(palette, T::TrayIconRow.get(), icon_seg));
                let color_seg = self.segmented_custom(
                    palette,
                    "settings-traycolor",
                    vec![
                        (IconColor::Purple, SegmentGlyph::Dot(IconColor::Purple), T::ColorPurple.get().to_string()),
                        (IconColor::Azure, SegmentGlyph::Dot(IconColor::Azure), T::ColorAzure.get().to_string()),
                    ],
                    st.tray_color,
                    cx,
                    |this, v, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.tray_color = v;
                            s.save();
                        }
                        crate::tray::refresh();
                        cx.notify();
                    },
                );
                body = body.child(self.setting_row(palette, T::IconColorRow.get(), color_seg));
            }
            SettingsTab::Window => {
                let animate = st.animate;
                let wheel = st.wheel_outside;
                let log_scale = st.log_scale;
                let osd = st.osd;
                let on_top = st.mixer_on_top;
                body = body
                    .child(self.switch_row(
                        palette,
                        "kamerton-set-animate",
                        T::Animation.get(),
                        animate,
                        cx,
                        |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.animate = !s.animate;
                            s.save();
                            cx.notify();
                        },
                    ))
                    .child(self.switch_row(
                        palette,
                        "kamerton-set-wheel",
                        T::WheelOutside.get(),
                        wheel,
                        cx,
                        |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.wheel_outside = !s.wheel_outside;
                            let v = s.wheel_outside;
                            s.save();
                            drop(s);
                            this.shared.wheel_outside.store(v, Ordering::SeqCst);
                            cx.notify();
                        },
                    ))
                    .child(self.switch_row(
                        palette,
                        "kamerton-set-log",
                        T::LogScale.get(),
                        log_scale,
                        cx,
                        |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.log_scale = !s.log_scale;
                            s.save();
                            drop(s);
                            crate::tray::refresh();
                            cx.notify();
                        },
                    ))
                    .child(self.switch_row(palette, "kamerton-set-osd", T::Osd.get(), osd, cx, |this, _w, cx| {
                        let mut s = this.shared.settings.lock().unwrap();
                        s.osd = !s.osd;
                        s.save();
                        cx.notify();
                    }))
                    .child(self.switch_row(
                        palette,
                        "kamerton-set-top",
                        T::MixerOnTop.get(),
                        on_top,
                        cx,
                        |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.mixer_on_top = !s.mixer_on_top;
                            s.save();
                            cx.notify();
                        },
                    ));
            }
            SettingsTab::System => {
                let auto = sys::autostart();
                body = body.child(self.switch_row(
                    palette,
                    "kamerton-set-auto",
                    T::Autostart.get(),
                    auto,
                    cx,
                    |_this, _w, cx| {
                        let now = !sys::autostart();
                        sys::set_autostart(now);
                        cx.notify();
                    },
                ));
                let upd = st.check_updates;
                let pre = st.prerelease;
                body = body
                    .child(self.switch_row(
                        palette,
                        "kamerton-set-updates",
                        T::CheckUpdates.get(),
                        upd,
                        cx,
                        |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.check_updates = !s.check_updates;
                            s.save();
                            cx.notify();
                        },
                    ))
                    .child(self.switch_row(
                        palette,
                        "kamerton-set-pre",
                        T::Prerelease.get(),
                        pre,
                        cx,
                        |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.prerelease = !s.prerelease;
                            s.save();
                            cx.notify();
                        },
                    ));
            }
            SettingsTab::Hidden => {
                let groups = source_groups(&self.all, &st);
                if groups.is_empty() {
                    body = body.child(Self::help_text(palette, T::NoSources));
                }
                for (i, (title, rows)) in groups.into_iter().enumerate() {
                    let mut header = div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(self.section_label_el(palette, title.get()));
                    if i == 0 {
                        header = header.child(self.info_button(palette, "visibility-help", T::Hidden.get(), cx));
                    } else {
                        header = header.pt(px(8.0));
                    }
                    body = body.child(header);
                    if i == 0 && self.help == Some("visibility-help") {
                        body = body.child(Self::help_text(palette, T::VisibilityHelp));
                    }
                    for (source, name) in rows {
                        let hidden = source.hidden(&st);
                        body = body.child(self.source_row(palette, source, name, hidden, cx));
                    }
                }
            }
        }
        col.child(body).into_any_element()
    }

    fn apply_language(&mut self, pref: LangPref, cx: &mut Context<Self>) {
        crate::texts::apply(pref);
        let lang = if crate::texts::english() { anvil_gpui::Lang::En } else { anvil_gpui::Lang::Ru };
        anvil_gpui::KitSettings::update(cx, |s| s.language = lang);
        anvil_gpui::set_language(cx, lang);
    }

    fn hotkey_field(
        &mut self,
        palette: Palette,
        slot: Slot,
        combo: Option<Combo>,
        name: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let capturing = self.capture.as_ref() == Some(&slot);
        let taken = combo.is_some() && self.shared.hotkey_free.lock().unwrap().get(&slot.key()).copied() == Some(false);
        let focus = self.focus_for(&format!("hk:{}", slot.key()), cx);
        self.register_activation(&format!("hk:{}", slot.key()), {
            let slot_c = slot.clone();
            move |this, window, cx| {
                this.start_capture(slot_c.clone());
                if let Some(h) = this.focus_map.get(&format!("hk:{}", slot_c.key())).cloned() {
                    h.focus(window, cx);
                }
                cx.notify();
            }
        });
        let (text, semibold, color) = if capturing {
            (T::PressKeys.get().to_string(), false, palette.accent_text)
        } else if let Some(c) = combo {
            (c.to_text(), true, palette.text)
        } else {
            ("—".to_string(), false, palette.faint)
        };
        let clear = combo.is_some() && !capturing;
        let mut field = div()
            .id(ElementId::Name(SharedString::from(format!("hkfield-{}", slot.key()))))
            .when(!capturing, |s| s.tooltip(tip(if clear { text.clone() } else { T::Change.get().to_string() })))
            .relative()
            .w_full()
            .h(px(28.0))
            .rounded(px(sizes::RADIUS_CONTROL))
            .cursor(CursorStyle::PointingHand)
            .track_focus(&focus)
            .role(anvil_gpui::gpui::Role::Button)
            .aria_label(format!("{name}: {text}"))
            .flex()
            .items_center()
            .justify_center()
            .px(px(4.0))
            .when(clear, |s| s.pr(px(26.0)))
            .when(taken, |s| s.pl(px(18.0)))
            .font(if semibold { font_semibold(12.0) } else { font_ui(12.0) })
            .text_size(px(12.0))
            .text_color(color)
            .child(div().min_w(px(0.0)).truncate().child(text));
        field = if capturing {
            field.bg(palette.soft(palette.accent)).border_2().border_color(palette.accent)
        } else {
            field.border_1().border_color(palette.border_strong).hover(|s| s.bg(palette.hover))
        };
        if taken {
            field = field.child(
                div().absolute().left(px(9.0)).top(px(10.5)).w(px(7.0)).h(px(7.0)).rounded(px(3.5)).bg(palette.danger),
            );
        }
        field = field.on_click(cx.listener({
            let slot_c = slot.clone();
            move |this, _e: &anvil_gpui::gpui::ClickEvent, window, cx| {
                if this.capture.as_ref() != Some(&slot_c) {
                    this.start_capture(slot_c.clone());
                    if let Some(h) = this.focus_map.get(&format!("hk:{}", slot_c.key())).cloned() {
                        h.focus(window, cx);
                    }
                    cx.notify();
                }
            }
        }));
        let mut wrap = div().relative().w_full().child(field);
        if clear {
            let label = format!("{}: {name}", T::ClearHotkey.get());
            let slot_c = slot.clone();
            let clear_focus = self.focus_for(&format!("hkclear:{}", slot.key()), cx);
            self.register_activation(&format!("hkclear:{}", slot.key()), {
                let slot_c = slot.clone();
                move |this, _w, cx| {
                    this.store_combo(slot_c.clone(), None);
                    cx.notify();
                }
            });
            wrap = wrap.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("hkclear-{}", slot.key()))))
                    .track_focus(&clear_focus)
                    .absolute()
                    .right(px(0.0))
                    .top(px(0.0))
                    .w(px(26.0))
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .role(anvil_gpui::gpui::Role::Button)
                    .aria_label(label.clone())
                    .tooltip(tip(label))
                    .hover(|s| s.bg(palette.hover))
                    .child(Icon::Close.element(px(14.0), palette.weak))
                    .on_click(cx.listener(move |this, _e: &anvil_gpui::gpui::ClickEvent, _w, cx| {
                        cx.stop_propagation();
                        this.store_combo(slot_c.clone(), None);
                        cx.notify();
                    })),
            );
        }
        wrap.into_any_element()
    }

    fn hotkey_line(
        &mut self,
        palette: Palette,
        name: &str,
        slot: Slot,
        combo: Option<Combo>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .h(px(36.0))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .font(font_ui(13.5))
                    .text_size(px(13.5))
                    .text_color(palette.text)
                    .child(div().truncate().child(name.to_string())),
            )
            .child(div().w(px(150.0)).flex_none().child(self.hotkey_field(palette, slot, combo, name, cx)))
            .into_any_element()
    }

    fn hotkey_card(
        &mut self,
        palette: Palette,
        icon: CardIcon,
        name: &str,
        badge: bool,
        fields: Vec<(&'static str, Slot, Option<Combo>)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon_el: AnyElement = match icon {
            CardIcon::Device(kind) => icons::device(16.0, palette.weak.into(), kind).into_any_element(),
            CardIcon::App => Icon::Window.element(px(16.0), palette.weak).into_any_element(),
        };
        let mut head = div()
            .h(px(if matches!(icon, CardIcon::App) { 30.0 } else { 18.0 }))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(icon_el)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .font(font_ui(13.5))
                    .text_size(px(13.5))
                    .text_color(palette.text)
                    .child(div().truncate().child(name.to_string())),
            );
        if let Some((_, Slot::App(_, exe), _)) = fields.first() {
            let exe = exe.clone();
            let id = format!("hk-trash-{exe}");
            if self.deleting_app.as_ref() == Some(&exe) {
                head = div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(palette.text)
                            .child(T::DeleteAppKeys.get().to_string()),
                    )
                    .child(
                        Button::danger(palette, "hk-delete", T::Delete.get())
                            .focus(self.focus_for("hk-delete", cx))
                            .on_click(cx, move |this, w, cx| {
                                this.remove_app_keys(&exe);
                                this.focus_for("dropdown:hk-add", cx).focus(w, cx);
                                cx.notify();
                            }),
                    )
                    .child(self.cancel_delete(palette, cx));
            } else {
                head = head.child(
                    IconButton::at(
                        palette,
                        ElementId::Name(id.clone().into()),
                        Icon::Trash,
                        T::DeleteAppKeys.get().to_string(),
                    )
                    .focus(self.focus_for(&id, cx))
                    .tooltip(T::DeleteAppKeys.get().to_string())
                    .on_click(cx, move |this, w, cx| {
                        this.stop_capture();
                        this.deleting_app = Some(exe.clone());
                        this.focus_for("cancel-delete", cx).focus(w, cx);
                        cx.notify();
                    }),
                );
            }
        }
        if badge {
            head = head.child(
                div()
                    .h(px(18.0))
                    .flex_none()
                    .px(px(7.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(palette.accent)
                    .flex()
                    .items_center()
                    .font(font_semibold(11.0))
                    .text_size(px(11.0))
                    .text_color(palette.accent_text)
                    .child(T::DefaultBadge.get().to_string()),
            );
        }
        let mut fields_row = div().flex().flex_row().gap(px(8.0));
        for (caption, slot, combo) in fields {
            fields_row = fields_row.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .h(px(14.0))
                            .font(font_ui(11.5))
                            .text_size(px(11.5))
                            .text_color(palette.weak)
                            .child(div().truncate().child(caption.to_string())),
                    )
                    .child(self.hotkey_field(palette, slot, combo, caption, cx)),
            );
        }
        div()
            .pb(px(8.0))
            .flex_none()
            .child(
                div()
                    .w_full()
                    .rounded(px(sizes::RADIUS_CARD))
                    .border_1()
                    .border_color(palette.border)
                    .px(px(10.0))
                    .py(px(9.0))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(head)
                    .child(fields_row),
            )
            .into_any_element()
    }

    fn cancel_delete(&mut self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        IconButton::at(palette, ElementId::Name("cancel-delete".into()), Icon::Close, T::Cancel.get().to_string())
            .focus(self.focus_for("cancel-delete", cx))
            .tooltip(T::Cancel.get().to_string())
            .on_click(cx, |this, _w, cx| {
                this.deleting = None;
                this.deleting_app = None;
                cx.notify();
            })
            .into_any_element()
    }

    fn remove_app_keys(&mut self, exe: &str) {
        self.stop_capture();
        let mut edit = self.shared.hotkey_edit.lock().unwrap();
        if matches!(edit.pending.as_ref().map(Request::target), Some(Slot::App(_,app)) if app == exe) {
            edit.pending = None;
        }
        let mut s = self.shared.settings.lock().unwrap();
        s.remove_hotkey_app(exe);
        s.save();
        drop(s);
        drop(edit);
        if self.focus_app.as_deref() == Some(exe) {
            self.focus_app = None;
        }
        self.deleting_app = None;
        crate::tray::reload_hotkeys();
    }

    fn add_app_picker(&mut self, palette: Palette, apps: Vec<(String, String)>, cx: &mut Context<Self>) -> AnyElement {
        if apps.is_empty() {
            return Self::help_text(palette, T::AppHotkeysHint);
        }
        let rules = self.page == Page::Rules;
        let (id, title) = if rules { ("rule-add", T::AddRule) } else { ("hk-add", T::AddApp) };
        let labels = apps.iter().map(|(_, name)| name.clone()).collect();
        self.dropdown(palette, id, title.get(), labels, None, WIDTH - 2.0 * PAD_X - 2.0, cx, move |this, idx, w, cx| {
            let Some((exe, _)) = apps.get(idx) else { return };
            let mut s = this.shared.settings.lock().unwrap();
            let focus = if rules {
                let i = s.rules.len();
                s.rules.push(AppRule { app: exe.clone(), ..Default::default() });
                format!("dropdown:rule-app-{i}")
            } else {
                s.hotkey_apps.insert(exe.clone());
                this.focus_app = Some(exe.clone());
                format!("hk:{}", Slot::App(AppAction::ALL[0], exe.clone()).key())
            };
            s.save();
            drop(s);
            if rules {
                crate::tray::refresh();
            }
            this.page_scroll.scroll_to_bottom();
            this.focus_for(&focus, cx).focus(w, cx);
            cx.notify();
        })
    }

    fn transfer_prompt(
        &mut self,
        palette: Palette,
        snapshot: &Snapshot,
        t: &Transfer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let describe = |slot: &Slot| match slot {
            Slot::Global(a) => format!("{} · {}", T::TabGeneral.get(), action_text(*a)),
            Slot::App(a, exe) => {
                let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
                format!("{name} · {}", app_action_text(*a))
            }
            Slot::Device(id) | Slot::DeviceVol(_, id) => {
                let name = snapshot
                    .devices
                    .iter()
                    .find(|d| d.id == *id)
                    .map(|d| d.name.as_str())
                    .unwrap_or_else(|| T::MissingDevice.get());
                let action = match slot {
                    Slot::DeviceVol(a, _) => app_action_text(*a),
                    _ => T::MakeDefaultShort.get(),
                };
                format!("{name} · {action}")
            }
        };
        let mut prompt = div()
            .min_h(px(HK_BODY_H))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pt(px(10.0))
            .font(font_ui(13.5))
            .text_size(px(13.5))
            .text_color(palette.text)
            .child(div().font(font_semibold(14.0)).text_size(px(14.0)).child(format!(
                "{} {}?",
                T::Reassign.get(),
                t.combo.to_text()
            )));
        for (label, slot) in [(T::AssignedTo, &t.source), (T::NewAssignment, &t.target)] {
            prompt = prompt.child(self.section_label_el(palette, label.get())).child(describe(slot));
        }
        if let Some(old) = t.previous {
            prompt =
                prompt.child(div().text_color(palette.weak).child(format!("{}: {}", T::Replaces.get(), old.to_text())));
        }
        prompt
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(8.0))
                    .child(
                        Button::secondary(palette, "hk-cancel", T::Cancel.get())
                            .focus(self.focus_for("hk-cancel", cx))
                            .on_click(cx, |this, _, cx| {
                                this.transfer = None;
                                cx.notify();
                            }),
                    )
                    .child(
                        Button::primary(palette, "hk-reassign", T::Reassign.get())
                            .focus(self.focus_for("hk-reassign", cx))
                            .on_click(cx, |this, _, cx| {
                                if let Some(t) = this.transfer.take() {
                                    this.submit_hotkey(Request::Transfer(t));
                                    cx.notify();
                                }
                            }),
                    ),
            )
            .into_any_element()
    }

    fn hotkeys_page(&mut self, palette: Palette, snapshot: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.shared.settings.lock().unwrap().clone();
        let mut col = div().flex().flex_col();
        col = col.child(self.page_header(palette, T::Hotkeys.get(), "kamerton-hotkeys-back", cx));
        col = col.child(div().h(px(6.0)).flex_none());
        let tab_idx = match self.hotkeys_tab {
            HotkeyTab::General => 0,
            HotkeyTab::Devices => 1,
            HotkeyTab::Apps => 2,
        };
        col = col.child(self.tab_bar(
            palette,
            "kamerton-hotkeys-tabs",
            T::Hotkeys.get(),
            &[T::TabGeneral.get(), T::TabDevices.get(), T::TabApps.get()],
            tab_idx,
            cx,
            |this, idx, _w, cx| {
                let next = match idx {
                    1 => HotkeyTab::Devices,
                    2 => HotkeyTab::Apps,
                    _ => HotkeyTab::General,
                };
                if next != this.hotkeys_tab {
                    this.stop_capture();
                    this.deleting_app = None;
                    this.page_scroll.set_offset(Default::default());
                }
                this.hotkeys_tab = next;
                cx.notify();
            },
        ));
        col = col.child(div().h(px(6.0)).flex_none());
        let mut body = div().min_h(px(HK_BODY_H)).flex().flex_col();
        if let Some(t) = self.transfer.clone() {
            return col.child(self.transfer_prompt(palette, snapshot, &t, cx)).into_any_element();
        }
        match self.hotkeys_tab {
            HotkeyTab::General => {
                let groups: [(&str, Vec<Action>); 3] = [
                    (T::GroupWindow.get(), vec![Action::Open, Action::Mixer]),
                    (T::GroupVolume.get(), vec![Action::Louder, Action::Quieter, Action::Mute]),
                    (T::OutputDevice.get(), vec![Action::NextOutput, Action::PrevOutput]),
                ];
                for (n, (title, actions)) in groups.into_iter().enumerate() {
                    if n > 0 {
                        body = body.child(div().h(px(8.0)).flex_none());
                    }
                    body = body.child(self.section_label_el(palette, title));
                    for a in actions {
                        body = body.child(self.hotkey_line(
                            palette,
                            action_text(a),
                            Slot::Global(a),
                            settings.hotkeys.get(&a).copied(),
                            cx,
                        ));
                    }
                }
            }
            HotkeyTab::Devices => {
                let outs = of_flow(snapshot, Flow::Render);
                if !outs.is_empty() {
                    body = body
                        .child(self.section_label_el(palette, T::OutputDevices.get()))
                        .child(div().h(px(4.0)).flex_none());
                }
                for d in outs {
                    let mut fields = vec![(
                        T::MakeDefaultShort.get(),
                        Slot::Device(d.id.clone()),
                        settings.device_hotkeys.get(&d.id).copied(),
                    )];
                    for a in AppAction::ALL {
                        fields.push((
                            app_action_text(a),
                            Slot::DeviceVol(a, d.id.clone()),
                            settings.device_vol_hotkeys.get(&(a, d.id.clone())).copied(),
                        ));
                    }
                    let kind = icons::device_kind(&d.name, false);
                    body = body.child(self.hotkey_card(
                        palette,
                        CardIcon::Device(kind),
                        &d.name,
                        d.is_default,
                        fields,
                        cx,
                    ));
                }
                let ins = of_flow(snapshot, Flow::Capture);
                if !ins.is_empty() {
                    body = body
                        .child(self.section_label_el(palette, T::InputDevices.get()))
                        .child(div().h(px(4.0)).flex_none());
                }
                for d in ins {
                    let fields = vec![(
                        T::MakeDefaultShort.get(),
                        Slot::Device(d.id.clone()),
                        settings.device_hotkeys.get(&d.id).copied(),
                    )];
                    let kind = icons::device_kind(&d.name, true);
                    body = body.child(self.hotkey_card(
                        palette,
                        CardIcon::Device(kind),
                        &d.name,
                        d.is_default,
                        fields,
                        cx,
                    ));
                }
            }
            HotkeyTab::Apps => {
                let mut exes: Vec<String> = settings.app_hotkeys.keys().map(|(_, e)| e.clone()).collect();
                exes.extend(settings.hotkey_apps.iter().cloned());
                exes.sort();
                exes.dedup();
                if let Some(e) = &self.focus_app {
                    exes.retain(|app| app != e);
                    exes.push(e.clone());
                }
                let mut apps = app_choices(snapshot, &settings);
                let had_apps = !apps.is_empty();
                apps.retain(|(exe, _)| !exes.contains(exe));
                for exe in exes {
                    let name = snapshot
                        .devices
                        .iter()
                        .flat_map(|d| &d.apps)
                        .find(|a| a.key.exe == exe)
                        .map(app_name)
                        .unwrap_or_else(|| exe.rsplit(['\\', '/']).next().unwrap_or(&exe).to_string());
                    let fields: Vec<_> = AppAction::ALL
                        .into_iter()
                        .map(|a| {
                            (
                                app_action_text(a),
                                Slot::App(a, exe.clone()),
                                settings.app_hotkeys.get(&(a, exe.clone())).copied(),
                            )
                        })
                        .collect();
                    body = body.child(self.hotkey_card(palette, CardIcon::App, &name, false, fields, cx));
                }
                body = body.child(if had_apps && apps.is_empty() {
                    Self::help_text(palette, T::AllAppsAdded)
                } else {
                    self.add_app_picker(palette, apps, cx)
                });
            }
        }
        col = col.child(body);
        col = col.child(div().h(px(6.0)).flex_none());
        let error = self.shared.hotkey_edit.lock().unwrap().error;
        let (hint, color) = match error {
            Some(Conflict::Duplicate) => (T::DuplicateHotkey.get(), palette.danger),
            Some(Conflict::Changed) => (T::HotkeyChanged.get(), palette.danger),
            Some(Conflict::Unavailable) => (T::UnavailableHotkey.get(), palette.danger),
            Some(Conflict::Invalid) => (T::InvalidHotkey.get(), palette.danger),
            None if self.capture.is_some() => (T::CaptureHint.get(), palette.weak),
            None => (T::HotkeysHint.get(), palette.weak),
        };
        col = col.child(
            div().min_h(px(38.0)).font(font_ui(11.5)).text_size(px(11.5)).text_color(color).child(hint.to_string()),
        );
        if self.shared.hotkey_free.lock().unwrap().values().any(|free| !free) {
            col = col.child(
                div()
                    .mt(px(3.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(7.0)).h(px(7.0)).rounded(px(3.5)).bg(palette.danger))
                    .child(
                        div()
                            .font(font_ui(11.5))
                            .text_size(px(11.5))
                            .text_color(palette.weak)
                            .child(T::Taken.get().to_string()),
                    ),
            );
        }
        col.into_any_element()
    }

    fn profile_input(
        &mut self,
        palette: Palette,
        index: usize,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(e) = self.profile_inputs.get(&index).cloned() {
            // Внешняя правка имени (не из этого поля) подхватывается, пока поле не в фокусе:
            // entity выбрасывается и пересоздаётся с актуальным именем в этом же кадре.
            let focus = self.focus_map.get(&format!("profile-name-{index}")).cloned();
            let focused = focus.as_ref().is_some_and(|f| f.is_focused(window));
            if focused || e.read(cx).text_value() == initial {
                return e;
            }
            self.profile_inputs.remove(&index);
        }
        let focus = self.focus_for(&format!("profile-name-{index}"), cx);
        let shared = Arc::clone(&self.shared);
        let entity = cx.new(|_cx| {
            TextInput::new(palette, SharedString::from(format!("Профиль {}", index + 1)), focus.clone())
                .element_id(ElementId::Name(SharedString::from(format!("profile-name-{index}"))))
                .value(initial.to_string())
                .clearable(false)
                .on_change(move |text: &str, _w, _cx| {
                    let mut st = shared.settings.lock().unwrap();
                    if let Some(p) = st.profiles.get_mut(index) {
                        p.name = text.to_string();
                    }
                    st.save();
                })
        });
        self.profile_inputs.insert(index, entity.clone());
        entity
    }

    fn profiles_page(
        &mut self,
        palette: Palette,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let st = self.shared.settings.lock().unwrap().clone();
        let mut col = div().flex().flex_col();
        col = col.child(self.page_header(palette, T::Profiles.get(), "kamerton-profiles-back", cx));
        col = col.child(div().h(px(6.0)).flex_none());
        let tab_idx = if self.profiles_tab == ProfilesTab::List { 1 } else { 0 };
        col = col.child(self.tab_bar(
            palette,
            "kamerton-profiles-tabs",
            T::Profiles.get(),
            &[T::TabMemory.get(), T::Profiles.get()],
            tab_idx,
            cx,
            |this, idx, _w, cx| {
                this.profiles_tab = if idx == 1 { ProfilesTab::List } else { ProfilesTab::Memory };
                cx.notify();
            },
        ));
        col = col.child(div().h(px(6.0)).flex_none());
        let mut body = div().min_h(px(PROFILES_BODY_H)).flex().flex_col();
        match self.profiles_tab {
            ProfilesTab::Memory => {
                let remember = st.remember;
                body = body.child(self.switch_row(
                    palette,
                    "kamerton-prof-remember",
                    T::RememberVolumes.get(),
                    remember,
                    cx,
                    |this, _w, cx| {
                        let mut s = this.shared.settings.lock().unwrap();
                        s.remember = !s.remember;
                        s.save();
                        cx.notify();
                    },
                ));
                body = body.child(div().h(px(4.0)).flex_none());
                let new_on = st.new_app_volume.is_some();
                body = body.child(self.switch_row(
                    palette,
                    "kamerton-prof-newapp",
                    T::NewAppVolume.get(),
                    new_on,
                    cx,
                    |this, _w, cx| {
                        let mut s = this.shared.settings.lock().unwrap();
                        s.new_app_volume = if s.new_app_volume.is_some() { None } else { Some(50) };
                        s.save();
                        cx.notify();
                    },
                ));
                if new_on {
                    body = body.child(self.percent_slider(
                        palette,
                        "newapp",
                        T::NewAppVolume.get(),
                        st.new_app_volume.unwrap_or(50),
                        0,
                        100,
                        PercentTarget::NewAppVolume,
                        cx,
                    ));
                }
            }
            ProfilesTab::List => {
                if st.profiles.is_empty() {
                    body = body.child(
                        div()
                            .font(font_ui(13.0))
                            .text_size(px(13.0))
                            .text_color(palette.weak)
                            .pb(px(8.0))
                            .child(T::NoProfiles.get().to_string()),
                    );
                }
                let name_of = |id: &Option<String>| -> String {
                    match id {
                        None => T::Never.get().to_string(),
                        Some(id) => snapshot
                            .devices
                            .iter()
                            .find(|d| &d.id == id)
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| T::NotConnected.get().to_string()),
                    }
                };
                for (i, p) in st.profiles.iter().enumerate() {
                    let input = self.profile_input(palette, i, &p.name, window, cx);
                    let mut row = div().flex().flex_row().items_center().gap(px(8.0));
                    row = row.child(div().w(px(150.0)).flex_none().child(anvil_gpui::NamedTextField::wrap(input)));
                    row = row.child(div().flex_1());
                    if self.deleting == Some(i) {
                        row = row
                            .child(
                                div()
                                    .font(font_ui(13.0))
                                    .text_size(px(13.0))
                                    .text_color(palette.text)
                                    .child(T::DeleteConfirm.get().to_string()),
                            )
                            .child(
                                Button::danger_at(
                                    palette,
                                    ElementId::Name(SharedString::from(format!("profile-delete-{i}"))),
                                    T::Delete.get().to_string(),
                                )
                                .focus(self.focus_for(&format!("profile-delete-{i}"), cx))
                                .on_click(cx, move |this, _w, cx| {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    if i < s.profiles.len() {
                                        s.profiles.remove(i);
                                    }
                                    s.save();
                                    drop(s);
                                    this.deleting = None;
                                    this.profile_inputs.clear();
                                    cx.notify();
                                }),
                            );
                    } else {
                        row = row
                            .child(
                                Button::secondary_at(
                                    palette,
                                    ElementId::Name(SharedString::from(format!("profile-apply-{i}"))),
                                    T::Apply.get().to_string(),
                                )
                                .focus(self.focus_for(&format!("profile-apply-{i}"), cx))
                                .on_click(cx, move |this, _w, cx| {
                                    crate::tray::run_profile(&this.shared, &this.control, i);
                                    cx.notify();
                                }),
                            )
                            .child(
                                IconButton::at(
                                    palette,
                                    ElementId::Name(SharedString::from(format!("profile-trash-{i}"))),
                                    Icon::Trash,
                                    T::Delete.get().to_string(),
                                )
                                .focus(self.focus_for(&format!("profile-trash-{i}"), cx))
                                .tooltip(T::Delete.get().to_string())
                                .on_click(cx, move |this, _w, cx| {
                                    this.deleting = Some(i);
                                    cx.notify();
                                }),
                            );
                    }
                    let output = if p.output.is_some() { name_of(&p.output) } else { "—".to_string() };
                    let summary = format!("{}: {} · {}: {}", T::Output.get(), output, T::Apps.get(), p.apps.len());
                    let mut labels = vec![T::Never.get().to_string()];
                    let mut ids: Vec<Option<String>> = vec![None];
                    for d in &snapshot.devices {
                        labels.push(d.name.clone());
                        ids.push(Some(d.id.clone()));
                    }
                    let sel = ids.iter().position(|x| x == &p.on_connect).unwrap_or(0);
                    let ids_pick: Vec<Option<String>> = ids.clone();
                    let mut card = div()
                        .rounded(px(sizes::RADIUS_CARD))
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.card)
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(row)
                        .child(div().font(font_ui(13.0)).text_size(px(13.0)).text_color(palette.weak).child(summary))
                        .child(
                            div()
                                .font(font_ui(13.0))
                                .text_size(px(13.0))
                                .text_color(palette.text)
                                .child(T::OnConnect.get().to_string()),
                        )
                        .child(self.dropdown(
                            palette,
                            &format!("profile-onconnect-{i}"),
                            T::OnConnect.get(),
                            labels,
                            sel,
                            296.0,
                            cx,
                            move |this, idx, _w, cx| {
                                let mut s = this.shared.settings.lock().unwrap();
                                if let (Some(p), Some(v)) = (s.profiles.get_mut(i), ids_pick.get(idx)) {
                                    p.on_connect = v.clone();
                                }
                                s.save();
                                cx.notify();
                            },
                        ));
                    card = card.child(div().h(px(0.0)));
                    body = body.child(div().pb(px(8.0)).child(card));
                }
                let snap_c = snapshot.clone();
                body = body.child(
                    Button::primary(palette, "kamerton-profile-save", T::SaveCurrent.get())
                        .focus(self.focus_for("profile-save", cx))
                        .on_click(cx, move |this, _w, cx| {
                            let mut s = this.shared.settings.lock().unwrap();
                            let name = format!("{} {}", T::ProfileName.get(), s.profiles.len() + 1);
                            s.profiles.push(crate::profiles::capture(&name, &snap_c));
                            s.save();
                            drop(s);
                            this.profile_inputs.clear();
                            cx.notify();
                        }),
                );
            }
        }
        col.child(body).into_any_element()
    }

    fn rules_page(&mut self, palette: Palette, snapshot: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let st = self.shared.settings.lock().unwrap().clone();
        let mut col = div().flex().flex_col();
        col = col.child(self.page_header(palette, T::Rules.get(), "kamerton-rules-back", cx));
        col = col.child(div().h(px(6.0)).flex_none());
        let running = rules::running_apps(snapshot);
        let app_name_of = |exe: &str| -> String {
            running
                .iter()
                .find(|(e, _)| e == exe)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_string())
        };
        let tab_idx = match self.rules_tab {
            RulesTab::Limit => 0,
            RulesTab::Duck => 1,
            RulesTab::Apps => 2,
        };
        col = col.child(self.tab_bar(
            palette,
            "kamerton-rules-tabs",
            T::Rules.get(),
            &[T::TabLimit.get(), T::DuckSection.get(), T::TabAppRules.get()],
            tab_idx,
            cx,
            |this, idx, _w, cx| {
                this.rules_tab = match idx {
                    1 => RulesTab::Duck,
                    2 => RulesTab::Apps,
                    _ => RulesTab::Limit,
                };
                this.deleting = None;
                this.page_scroll.set_offset(Default::default());
                cx.notify();
            },
        ));
        col = col.child(div().h(px(6.0)).flex_none());
        let mut body = div().min_h(px(RULES_BODY_H)).flex().flex_col();
        match self.rules_tab {
            RulesTab::Limit => {
                let dev_on = st.limit_device.is_some();
                body = body.child(self.switch_row(
                    palette,
                    "kamerton-rule-limitdev",
                    T::LimitDevice.get(),
                    dev_on,
                    cx,
                    |this, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.limit_device =
                                if s.limit_device.is_some() { None } else { Some(s.limit_device.unwrap_or(80)) };
                            s.save();
                        }
                        crate::tray::refresh();
                        cx.notify();
                    },
                ));
                if dev_on {
                    body = body.child(self.percent_slider(
                        palette,
                        "limit-device",
                        T::LimitDevice.get(),
                        st.limit_device.unwrap_or(80),
                        1,
                        99,
                        PercentTarget::LimitDevice,
                        cx,
                    ));
                }
                let night = st.night;
                body = body.child(self.switch_row(
                    palette,
                    "kamerton-rule-night",
                    T::NightSwitch.get(),
                    night,
                    cx,
                    |this, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.night = !s.night;
                            s.save();
                        }
                        crate::tray::refresh();
                        cx.notify();
                    },
                ));
                if night {
                    let from_labels: Vec<String> = (0..48).map(|k| rules::time_text(k * 30)).collect();
                    let from_sel = time_selected(st.night_from);
                    let to_sel = time_selected(st.night_to);
                    let mut from_labels = from_labels;
                    if !st.night_from.is_multiple_of(30) {
                        from_labels.insert(0, rules::time_text(st.night_from));
                    }
                    let mut to_labels: Vec<String> = (0..48).map(|k| rules::time_text(k * 30)).collect();
                    if !st.night_to.is_multiple_of(30) {
                        to_labels.insert(0, rules::time_text(st.night_to));
                    }
                    body = body.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font(font_ui(13.0))
                                    .text_size(px(13.0))
                                    .text_color(palette.text)
                                    .child(T::NightFrom.get().to_string()),
                            )
                            .child(self.dropdown(
                                palette,
                                "night-from",
                                T::NightFrom.get(),
                                from_labels,
                                from_sel,
                                86.0,
                                cx,
                                move |this, idx, _w, cx| {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    s.night_from = time_value(&s.night_from, idx);
                                    s.save();
                                    crate::tray::refresh();
                                    cx.notify();
                                },
                            ))
                            .child(
                                div()
                                    .font(font_ui(13.0))
                                    .text_size(px(13.0))
                                    .text_color(palette.text)
                                    .child(T::NightTo.get().to_string()),
                            )
                            .child(self.dropdown(
                                palette,
                                "night-to",
                                T::NightTo.get(),
                                to_labels,
                                to_sel,
                                86.0,
                                cx,
                                move |this, idx, _w, cx| {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    s.night_to = time_value(&s.night_to, idx);
                                    s.save();
                                    crate::tray::refresh();
                                    cx.notify();
                                },
                            )),
                    );
                    body = body.child(
                        div()
                            .font(font_ui(13.0))
                            .text_size(px(13.0))
                            .text_color(palette.text)
                            .pt(px(6.0))
                            .child(T::NightLimit.get().to_string()),
                    );
                    body = body.child(self.percent_slider(
                        palette,
                        "night-limit",
                        T::NightLimit.get(),
                        st.night_limit,
                        1,
                        99,
                        PercentTarget::NightLimit,
                        cx,
                    ));
                }
                for (exe, cap) in st.limit_apps.iter() {
                    let exe_c = exe.clone();
                    body = body.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .font(font_ui(13.0))
                                    .text_size(px(13.0))
                                    .text_color(palette.text)
                                    .child(div().truncate().child(app_name_of(exe))),
                            )
                            .child(
                                IconButton::at(
                                    palette,
                                    ElementId::Name(SharedString::from(format!("limit-trash-{exe}"))),
                                    Icon::Trash,
                                    T::Delete.get().to_string(),
                                )
                                .focus(self.focus_for(&format!("limit-trash:{exe}"), cx))
                                .tooltip(T::Delete.get().to_string())
                                .on_click(cx, move |this, _w, cx| {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    s.limit_apps.remove(&exe_c);
                                    s.save();
                                    drop(s);
                                    crate::tray::refresh();
                                    cx.notify();
                                }),
                            ),
                    );
                    let limit_name = app_name_of(exe);
                    body = body.child(self.percent_slider(
                        palette,
                        &format!("limit-app:{exe}"),
                        &limit_name,
                        *cap,
                        1,
                        99,
                        PercentTarget::LimitApp(exe.clone()),
                        cx,
                    ));
                }
                let free: Vec<&(String, String)> =
                    running.iter().filter(|(e, _)| !st.limit_apps.contains_key(e)).collect();
                if !free.is_empty() {
                    let mut labels = vec![T::AddApp.get().to_string()];
                    let mut exes = vec![String::new()];
                    for (e, n) in &free {
                        labels.push(n.clone());
                        exes.push(e.clone());
                    }
                    body = body.child(self.dropdown(
                        palette,
                        "limit-add",
                        T::AddApp.get(),
                        labels,
                        0,
                        296.0,
                        cx,
                        move |this, idx, _w, cx| {
                            if idx > 0
                                && let Some(exe) = exes.get(idx)
                            {
                                let mut s = this.shared.settings.lock().unwrap();
                                s.limit_apps.insert(exe.clone(), 80);
                                s.save();
                                drop(s);
                                crate::tray::refresh();
                            }
                            cx.notify();
                        },
                    ));
                }
                body = body.child(
                    div()
                        .pt(px(6.0))
                        .font(font_ui(13.0))
                        .text_size(px(13.0))
                        .text_color(palette.weak)
                        .child(T::LimitNote.get().to_string()),
                );
            }
            RulesTab::Duck => {
                let duck = st.duck;
                body = body.child(self.switch_row(
                    palette,
                    "kamerton-rule-duck",
                    T::DuckSwitch.get(),
                    duck,
                    cx,
                    |this, _w, cx| {
                        {
                            let mut s = this.shared.settings.lock().unwrap();
                            s.duck = !s.duck;
                            s.save();
                        }
                        crate::tray::refresh();
                        cx.notify();
                    },
                ));
                if duck {
                    body = body.child(
                        div()
                            .font(font_ui(13.0))
                            .text_size(px(13.0))
                            .text_color(palette.text)
                            .child(T::DuckLevel.get().to_string()),
                    );
                    body = body.child(self.percent_slider(
                        palette,
                        "duck-level",
                        T::DuckLevel.get(),
                        st.duck_level,
                        5,
                        95,
                        PercentTarget::DuckLevel,
                        cx,
                    ));
                    body = body.child(
                        div()
                            .font(font_ui(13.0))
                            .text_size(px(13.0))
                            .text_color(palette.text)
                            .pt(px(6.0))
                            .child(T::DuckApps.get().to_string()),
                    );
                    for exe in st.duck_apps.iter() {
                        let exe_c = exe.clone();
                        body = body.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .font(font_ui(13.0))
                                        .text_size(px(13.0))
                                        .text_color(palette.text)
                                        .child(div().truncate().child(app_name_of(exe))),
                                )
                                .child(
                                    IconButton::at(
                                        palette,
                                        ElementId::Name(SharedString::from(format!("duck-trash-{exe}"))),
                                        Icon::Trash,
                                        T::Delete.get().to_string(),
                                    )
                                    .focus(self.focus_for(&format!("duck-trash:{exe}"), cx))
                                    .tooltip(T::Delete.get().to_string())
                                    .on_click(cx, move |this, _w, cx| {
                                        let mut s = this.shared.settings.lock().unwrap();
                                        s.duck_apps.remove(&exe_c);
                                        s.save();
                                        drop(s);
                                        crate::tray::refresh();
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                    let free: Vec<&(String, String)> =
                        running.iter().filter(|(e, _)| !st.duck_apps.contains(e)).collect();
                    if !free.is_empty() {
                        let mut labels = vec![T::AddApp.get().to_string()];
                        let mut exes = vec![String::new()];
                        for (e, n) in &free {
                            labels.push(n.clone());
                            exes.push(e.clone());
                        }
                        body = body.child(self.dropdown(
                            palette,
                            "duck-add",
                            T::AddApp.get(),
                            labels,
                            0,
                            296.0,
                            cx,
                            move |this, idx, _w, cx| {
                                if idx > 0
                                    && let Some(exe) = exes.get(idx)
                                {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    s.duck_apps.insert(exe.clone());
                                    s.save();
                                    drop(s);
                                    crate::tray::refresh();
                                }
                                cx.notify();
                            },
                        ));
                    }
                    if self.help != Some("duck-help") {
                        body = body.child(div().pt(px(6.0)).child(Self::help_text(palette, T::DuckNote)));
                    }
                }
            }
            RulesTab::Apps => {
                let running = app_choices(snapshot, &st);
                if st.rules.is_empty() {
                    body = body.child(
                        div()
                            .font(font_ui(13.0))
                            .text_size(px(13.0))
                            .text_color(palette.weak)
                            .pb(px(8.0))
                            .child(T::NoRules.get().to_string()),
                    );
                }
                let device_name = |id: &str| -> String {
                    snapshot
                        .devices
                        .iter()
                        .find(|d| d.id == id)
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| T::NotConnected.get().to_string())
                };
                let outputs_list: Vec<&Device> = outputs(snapshot);
                for (i, r) in st.rules.iter().enumerate() {
                    // Программа правила.
                    let mut app_labels: Vec<String> = Vec::new();
                    let mut app_exes: Vec<String> = Vec::new();
                    if !r.app.is_empty() && !running.iter().any(|(e, _)| e == &r.app) {
                        app_labels.push(app_name_of(&r.app));
                        app_exes.push(r.app.clone());
                    }
                    for (e, n) in &running {
                        app_labels.push(n.clone());
                        app_exes.push(e.clone());
                    }
                    if app_labels.is_empty() {
                        app_labels.push(T::PickApp.get().to_string());
                        app_exes.push(String::new());
                    }
                    let app_sel = app_exes.iter().position(|e| e == &r.app).unwrap_or(0);
                    let mut when_labels = vec![T::WhenRunning.get().to_string()];
                    let mut when_vals: Vec<When> = vec![When::Running];
                    for d in &snapshot.devices {
                        when_labels.push(format!("{} {}", T::WhenWith.get(), d.name));
                        when_vals.push(When::WithDevice(d.id.clone()));
                    }
                    let when_sel = when_vals.iter().position(|w| w == &r.when).unwrap_or(0);
                    let mut dev_labels = vec![T::KeepDevice.get().to_string(), T::AsSystem.get().to_string()];
                    let mut dev_vals: Vec<DeviceAct> = vec![DeviceAct::Keep, DeviceAct::System];
                    if let DeviceAct::Device(id) = &r.device
                        && !outputs_list.iter().any(|d| &d.id == id)
                    {
                        dev_labels.push(device_name(id));
                        dev_vals.push(DeviceAct::Device(id.clone()));
                    }
                    for d in &outputs_list {
                        dev_labels.push(d.name.clone());
                        dev_vals.push(DeviceAct::Device(d.id.clone()));
                    }
                    let dev_sel = dev_vals.iter().position(|v| v == &r.device).unwrap_or(0);
                    let mut top_row = div().flex().flex_row().items_center().gap(px(8.0));
                    if self.deleting != Some(i) {
                        top_row = top_row.child(self.dropdown(
                            palette,
                            &format!("rule-app-{i}"),
                            T::PickApp.get(),
                            app_labels,
                            app_sel,
                            190.0,
                            cx,
                            move |this, idx, _w, cx| {
                                let mut s = this.shared.settings.lock().unwrap();
                                if let (Some(rule), Some(exe)) = (s.rules.get_mut(i), app_exes.get(idx)) {
                                    rule.app = exe.clone();
                                }
                                s.save();
                                crate::tray::refresh();
                                cx.notify();
                            },
                        ));
                        top_row = top_row.child(div().flex_1());
                    }
                    if self.deleting == Some(i) {
                        top_row = top_row
                            .child(
                                div()
                                    .font(font_ui(13.0))
                                    .text_size(px(13.0))
                                    .text_color(palette.text)
                                    .flex_1()
                                    .child(T::DeleteRuleConfirm.get().to_string()),
                            )
                            .child(
                                Button::danger_at(
                                    palette,
                                    ElementId::Name(SharedString::from(format!("rule-delete-{i}"))),
                                    T::Delete.get().to_string(),
                                )
                                .focus(self.focus_for(&format!("rule-delete-{i}"), cx))
                                .on_click(cx, move |this, w, cx| {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    if i < s.rules.len() {
                                        s.rules.remove(i);
                                    }
                                    let next = if s.rules.is_empty() {
                                        "dropdown:rule-add".to_string()
                                    } else {
                                        format!("dropdown:rule-app-{}", i.min(s.rules.len() - 1))
                                    };
                                    s.save();
                                    drop(s);
                                    this.deleting = None;
                                    this.focus_for(&next, cx).focus(w, cx);
                                    crate::tray::refresh();
                                    cx.notify();
                                }),
                            )
                            .child(self.cancel_delete(palette, cx));
                    } else {
                        top_row = top_row.child(
                            IconButton::at(
                                palette,
                                ElementId::Name(SharedString::from(format!("rule-trash-{i}"))),
                                Icon::Trash,
                                T::Delete.get().to_string(),
                            )
                            .focus(self.focus_for(&format!("rule-trash-{i}"), cx))
                            .tooltip(T::Delete.get().to_string())
                            .on_click(cx, move |this, w, cx| {
                                this.deleting = Some(i);
                                this.focus_for("cancel-delete", cx).focus(w, cx);
                                cx.notify();
                            }),
                        );
                    }
                    let vol_on = r.volume.is_some();
                    let vol_val = r.volume.unwrap_or(100);
                    let mute_on = r.muted == Some(true);
                    let mut card = div()
                        .rounded(px(sizes::RADIUS_CARD))
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.card)
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(top_row)
                        .child(
                            div()
                                .font(font_ui(13.0))
                                .text_size(px(13.0))
                                .text_color(palette.text)
                                .child(T::RuleWhen.get().to_string()),
                        )
                        .child(self.dropdown(
                            palette,
                            &format!("rule-when-{i}"),
                            T::RuleWhen.get(),
                            when_labels,
                            when_sel,
                            296.0,
                            cx,
                            move |this, idx, _w, cx| {
                                let mut s = this.shared.settings.lock().unwrap();
                                if let (Some(rule), Some(w)) = (s.rules.get_mut(i), when_vals.get(idx)) {
                                    rule.when = w.clone();
                                }
                                s.save();
                                crate::tray::refresh();
                                cx.notify();
                            },
                        ))
                        .child(
                            div()
                                .font(font_ui(13.0))
                                .text_size(px(13.0))
                                .text_color(palette.text)
                                .child(T::RuleDevice.get().to_string()),
                        )
                        .child(self.dropdown(
                            palette,
                            &format!("rule-device-{i}"),
                            T::RuleDevice.get(),
                            dev_labels,
                            dev_sel,
                            296.0,
                            cx,
                            move |this, idx, _w, cx| {
                                let mut s = this.shared.settings.lock().unwrap();
                                if let (Some(rule), Some(v)) = (s.rules.get_mut(i), dev_vals.get(idx)) {
                                    rule.device = v.clone();
                                }
                                s.save();
                                crate::tray::refresh();
                                cx.notify();
                            },
                        ))
                        .child(
                            div().py(px(2.0)).child(
                                Switch::at(
                                    palette,
                                    ElementId::Name(SharedString::from(format!("rule-volsw-{i}"))),
                                    T::RuleVolume.get().to_string(),
                                    vol_on,
                                )
                                .label(T::RuleVolume.get().to_string())
                                .focus(self.focus_for(&format!("rule-volsw-{i}"), cx))
                                .on_click(cx, move |this, _w, cx| {
                                    let mut s = this.shared.settings.lock().unwrap();
                                    if let Some(rule) = s.rules.get_mut(i) {
                                        rule.volume =
                                            if rule.volume.is_some() { None } else { Some(rule.volume.unwrap_or(100)) };
                                    }
                                    s.save();
                                    drop(s);
                                    crate::tray::refresh();
                                    cx.notify();
                                }),
                            ),
                        );
                    if vol_on {
                        card = card.child(self.percent_slider(
                            palette,
                            &format!("rule-volume-{i}"),
                            T::RuleVolume.get(),
                            vol_val,
                            0,
                            100,
                            PercentTarget::RuleVolume(i),
                            cx,
                        ));
                    }
                    card = card.child(
                        div().py(px(2.0)).child(
                            Switch::at(
                                palette,
                                ElementId::Name(SharedString::from(format!("rule-mutesw-{i}"))),
                                T::RuleMute.get().to_string(),
                                mute_on,
                            )
                            .label(T::RuleMute.get().to_string())
                            .focus(self.focus_for(&format!("rule-mutesw-{i}"), cx))
                            .on_click(cx, move |this, _w, cx| {
                                let mut s = this.shared.settings.lock().unwrap();
                                if let Some(rule) = s.rules.get_mut(i) {
                                    rule.muted = if rule.muted == Some(true) { None } else { Some(true) };
                                }
                                s.save();
                                drop(s);
                                crate::tray::refresh();
                                cx.notify();
                            }),
                        ),
                    );
                    body = body.child(div().pb(px(8.0)).child(card));
                }
                body = body.child(self.add_app_picker(palette, running, cx));
            }
        }
        col.child(body).into_any_element()
    }
}

/// Значок карточки на странице «Горячие клавиши».
#[derive(Clone, Copy)]
enum CardIcon {
    Device(DeviceKind),
    App,
}

/// Индекс выбранного времени в списке с шагом 30 минут (с вставкой некратного впереди — см. `time_inserted`).
fn time_selected(minutes: u16) -> usize {
    if minutes.is_multiple_of(30) { (minutes / 30) as usize } else { 0 }
}

/// Значение времени по индексу списка (с учётом вставленного некратного в начале).
fn time_value(current: &u16, idx: usize) -> u16 {
    if !(*current).is_multiple_of(30) {
        if idx == 0 {
            return *current;
        }
        ((idx - 1) * 30) as u16
    } else {
        (idx * 30) as u16
    }
}

/// Выдуманный снимок для проверки вида: колонки и двое одинаковых наушников, у двух программ звук идёт в разные.
fn demo_snapshot() -> Option<Snapshot> {
    std::env::var_os("KAMERTON_DEMO_MIXER")?;
    let app = |device: &str, exe: &str, name: &str, volume: f32, pinned: Option<&str>| AudioApp {
        key: AppKey { device: device.into(), exe: exe.into() },
        name: name.into(),
        path: None,
        volume,
        muted: false,
        system: false,
        pids: vec![100],
        pinned: pinned.map(str::to_string),
    };
    let device = |id: &str, name: &str, default: bool, flow: Flow, apps: Vec<AudioApp>| Device {
        id: id.into(),
        name: name.into(),
        flow,
        volume: 0.54,
        muted: false,
        is_default: default,
        is_comm: default,
        balance: None,
        apps,
    };
    Some(Snapshot {
        can_route: true,
        devices: vec![
            device(
                "spk",
                "Speakers (Demo Audio)",
                true,
                Flow::Render,
                vec![app("spk", "unity.exe", "Unity Editor", 1.0, None)],
            ),
            device(
                "hp5",
                "Headphones (WH-1000XM5 Stereo)",
                false,
                Flow::Render,
                vec![app("hp5", "spotify.exe", "Spotify", 0.62, Some("hp5"))],
            ),
            device(
                "hp4",
                "Headphones (WH-1000XM4 Stereo)",
                false,
                Flow::Render,
                vec![app("hp4", "discord.exe", "Discord", 0.35, Some("hp4"))],
            ),
            device("mic", "Microphone (Demo Audio)", true, Flow::Capture, vec![]),
        ],
    })
}

impl Render for FlyoutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._activation.is_none() {
            self._activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                this.on_activation(window, cx);
            }));
        }
        self.ensure_tasks(window, cx);
        if std::env::var_os("KAMERTON_TRACE").is_some() && self.frames.is_multiple_of(60) {
            eprintln!(
                "trace: gpui viewport {}x{} scale {}",
                f32::from(window.viewport_size().width),
                f32::from(window.viewport_size().height),
                window.scale_factor()
            );
        }
        let theme_pref = self.shared.settings.lock().unwrap().theme;
        crate::contrast::follow(cx, theme_choice(theme_pref));
        let palette = crate::contrast::palette(cx, window);
        self.process_shared(window, cx);
        if self.mixer {
            return self.mixer_window_render(window, cx, palette);
        }
        if self.shared.state.load(Ordering::SeqCst) == OSD {
            let el = self.osd_render(palette, window, cx);
            // Снимок OSD (`KAMERTON_PAGE=osd` + `KAMERTON_SNAP`): основной snap-триггер ниже
            // недостижим (early return), а `frames` считается только в обычном окне — без этого
            // OSD-снимок висел до внешнего тайм-аута (у демо `until` = час). Реальный таймер
            // скрытия по `until` остаётся в `osd_render`/`hide_osd`.
            let snapping = std::env::var_os("KAMERTON_SNAP").is_some();
            if snapping {
                self.frames += 1;
                if self.frames >= 10 {
                    let weak = cx.entity().downgrade();
                    window.on_next_frame(move |_w, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            sys::cloak(this.hwnd, false);
                            crate::snap::window_png(this.hwnd, &std::env::var("KAMERTON_SNAP").unwrap_or_default());
                            cx.quit();
                        });
                    });
                } else {
                    window.request_animation_frame();
                }
            }
            if self.osd_reveal {
                let weak = cx.entity().downgrade();
                window.on_next_frame(move |_w, cx| {
                    let _ = weak.update(cx, |this, _cx| this.after_frame());
                });
            }
            return el;
        }
        let warming = !self.started && !self.standalone;
        if self.shared.state.load(Ordering::SeqCst) == HIDDEN && !warming {
            return div().size_full().bg(palette.card).into_any_element();
        }
        self.frames += 1;
        if !warming && self.shared.close.load(Ordering::SeqCst) && self.shared.state.load(Ordering::SeqCst) == OPEN {
            self.close(window);
            return div().size_full().bg(palette.card).into_any_element();
        }
        let Ok(all) = self.control.snapshot() else {
            return div().size_full().bg(palette.card).into_any_element();
        };
        let all = self.demo.clone().unwrap_or(all);
        let snapshot = self.shared.visible(&all);
        self.all = all;
        let peaks: HashMap<Target, f32> = self.control.peaks().into_iter().collect();
        let log = self.shared.settings.lock().unwrap().log_scale;
        // Смена масштаба: окно встало не туда — вернуть на место.
        if self.slide.is_none()
            && let (Some([x, y, w, h]), Some(r)) = (self.placed.get(), sys::window_rect(self.hwnd))
            && (r.left != x || r.top != y || r.right - r.left != w || r.bottom - r.top != h)
        {
            self.layout(window);
        }
        if let Some(start) = self.slide {
            if start.elapsed().as_secs_f32() >= SLIDE_SECS {
                self.slide = None;
            } else {
                self.layout(window);
            }
        }
        // Прогресс раскрытия строк программ.
        {
            let dt = self.last_frame.elapsed().as_secs_f32();
            self.last_frame = Instant::now();
            let forced = std::env::var_os("KAMERTON_EXPAND").is_some();
            let focused = if window.last_input_was_keyboard()
                && let Some(Target::App(k)) = self.focused_slider_target(window, cx)
            {
                Some(key_id(&k))
            } else {
                None
            };
            for (key, prog) in self.expand_progress.iter_mut() {
                let want = if forced || focused.as_ref() == Some(key) { 1.0 } else { 0.0 };
                let step = dt / 0.2;
                *prog = if *prog < want { (*prog + step).min(want) } else { (*prog - step).max(want) };
            }
        }
        self.row_extra = std::mem::take(&mut self.row_extra_next);
        let want = if self.page != Page::Mixer {
            *self.page_measure.borrow()
        } else {
            content_height(&snapshot, self.shared.expanded()) + self.row_extra
        };
        if (self.want_h - want).abs() > 0.5 {
            self.want_h = want;
            self.layout(window);
        }
        if self.page != Page::Settings {
            self.about.played = false;
        }
        self.slider_targets.clear();
        self.dragging_sliders.clear();

        if self.reveal && !self.root_focus_done {
            self.root_focus_done = true;
            let h = self.focus_for("root", cx);
            window.focus(&h, cx);
        }
        let root_focus = self.focus_for("root", cx);
        let mut root = div()
            .id("kamerton-root")
            .track_focus(&root_focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.card)
            .border_1()
            .border_color(palette.border_strong)
            .rounded(px(sizes::RADIUS_WINDOW))
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key))
            .child(Self::drag_events(cx))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev));
        if self.page != Page::Mixer {
            let scale = window.scale_factor();
            let content: AnyElement = match self.page {
                Page::Profiles => self.profiles_page(palette, &snapshot, window, cx),
                Page::Rules => self.rules_page(palette, &snapshot, cx),
                Page::Settings => self.settings_page(palette, scale, cx),
                _ => self.hotkeys_page(palette, &snapshot, cx),
            };
            let measure = Rc::clone(&self.page_measure);
            let wrapped = div()
                .on_children_prepainted(move |bounds, _w, _cx| {
                    if let Some(b) = bounds.first() {
                        *measure.borrow_mut() = f32::from(b.size.height) + 2.0 * PAD_Y + 2.0;
                    }
                })
                .px(px(PAD_X))
                .pt(px(PAD_Y))
                .pb(px(PAD_Y))
                .flex()
                .flex_col()
                .child(content);
            root = root.child(
                div()
                    .id("kamerton-page-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.page_scroll.clone())
                    .child(wrapped),
            );
        } else {
            let mut body_col = div().flex().flex_col().pt(px(TOP));
            let outs = outputs(&snapshot);
            let expanded = self.shared.expanded();
            let ins = if expanded { of_flow(&snapshot, Flow::Capture) } else { Vec::new() };
            if outs.is_empty() && ins.is_empty() {
                let note = if self.all.devices.iter().any(|d| d.flow == Flow::Render || expanded) {
                    T::SourcesHidden
                } else {
                    T::NoDevices
                };
                body_col = body_col.child(div().px(px(PAD_X)).child(self.note_row(palette, note.get())));
            }
            if !outs.is_empty() {
                body_col = body_col.child(self.section(
                    palette,
                    &outs,
                    T::OutputDevice.get(),
                    &peaks,
                    &snapshot,
                    true,
                    log,
                    cx,
                ));
            }
            if !ins.is_empty() {
                if !outs.is_empty() {
                    body_col = body_col.child(self.divider_row(palette));
                }
                body_col = body_col.child(self.section(
                    palette,
                    &ins,
                    T::InputDevice.get(),
                    &peaks,
                    &snapshot,
                    false,
                    log,
                    cx,
                ));
            }
            root = root
                .child(footer_backdrop(palette))
                .child(
                    div()
                        .id("kamerton-body-scroll")
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.body_scroll.clone())
                        .child(body_col),
                )
                .child(div().h(px(BOTTOM)).flex_none())
                .child(self.footer(palette, cx));
        }
        root = root
            .child(self.drag_overlay(palette, window))
            .child(self.route_overlay(palette, window, cx))
            .child(self.dropdown_overlay(palette, window, cx))
            .child(self.menu_overlay(palette, window, cx));

        // После кадра: снять плащ / спрятать прогрев / снимок.
        let snapping = std::env::var_os("KAMERTON_SNAP").is_some();
        if self.reveal || self.osd_reveal || !self.started || (snapping && self.frames >= 10) {
            let weak = cx.entity().downgrade();
            let do_snap = snapping && self.frames >= 10;
            window.on_next_frame(move |_w, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if do_snap {
                        let path = std::env::var("KAMERTON_SNAP").unwrap_or_default();
                        sys::cloak(this.hwnd, false);
                        crate::snap::window_png(this.hwnd, &path);
                        cx.quit();
                        return;
                    }
                    this.after_frame();
                });
            });
        }
        // Непрерывные кадры, пока что-то движется.
        let expanding = self.expand_progress.values().any(|p| *p > 0.001 && *p < 0.999);
        let about_anim = self.page == Page::Settings && {
            let now = self.about.clock.elapsed().as_secs_f64();
            let still = !anvil_gpui::motion::animations_enabled();
            self.about.scene.wants_frames(now, still)
        };
        if self.slide.is_some() || expanding || about_anim || (self.row_extra_next - self.row_extra).abs() > 0.01 {
            window.request_animation_frame();
        }
        root.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::App as AudioAppRec;

    fn dev(id: &str, default: bool, apps: usize) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            flow: Flow::Render,
            volume: 0.5,
            muted: false,
            is_default: default,
            is_comm: false,
            balance: None,
            apps: (0..apps)
                .map(|i| AudioAppRec {
                    key: AppKey { device: id.into(), exe: format!("{i}.exe") },
                    name: format!("{i}"),
                    path: None,
                    volume: 1.0,
                    muted: false,
                    system: false,
                    pids: vec![i as u32],
                    pinned: None,
                })
                .collect(),
        }
    }

    #[test]
    fn hover_requires_a_routable_app_and_another_visible_device_of_the_same_flow() {
        let mut s = Snapshot { can_route: true, devices: vec![dev("a", true, 1)] };
        let mut app = s.devices[0].apps[0].clone();
        assert!(matches!(drag_unavailable(&s, &app, Flow::Render), Some(T::RouteMissing)));
        let mut mic = dev("mic", false, 0);
        mic.flow = Flow::Capture;
        s.devices.push(mic);
        assert!(drag_unavailable(&s, &app, Flow::Render).is_some());
        s.devices.push(dev("b", false, 0));
        assert!(drag_unavailable(&s, &app, Flow::Render).is_none());
        s.can_route = false;
        assert!(drag_unavailable(&s, &app, Flow::Render).is_some());
        s.can_route = true;
        app.system = true;
        assert!(drag_unavailable(&s, &app, Flow::Render).is_some());
    }

    #[test]
    fn route_click_tolerates_jitter_and_drag_stays_started() {
        let origin = point(px(30.), px(50.));
        let app = DragApp {
            key: AppKey { device: "a".into(), exe: "player.exe".into() },
            name: "Player".into(),
            image: None,
            flow: Flow::Render,
            unavailable: None,
        };
        let mut drag = DragState::new(app, origin);
        drag.update(point(px(31.), px(52.)));
        assert!(!drag.moved);
        drag.update(point(px(34.), px(50.)));
        drag.update(origin);
        assert!(drag.moved);
        assert!(drag.show_preview());
        drag.cancelled = true;
        drag.update(point(px(90.), px(80.)));
        assert!(!drag.show_preview());
    }

    #[test]
    fn route_details_distinguish_active_session_from_assignment() {
        let mut current = dev("speakers", true, 1);
        current.apps[0].pinned = Some("phones".into());
        let devices = [current, dev("phones", false, 0)];
        let app = &devices[0].apps[0];
        assert_eq!(assigned_device(app, &devices, Flow::Render).unwrap().name, "phones");
        assert_eq!(app.key.device, "speakers");
        assert!(assigned_device(app, &devices, Flow::Capture).is_none());
        assert!(assigned_device(app, &devices[..1], Flow::Render).is_none());
    }

    #[test]
    fn demo_drop_moves_the_session_and_can_be_reversed() {
        let mut mic = dev("mic", true, 0);
        mic.flow = Flow::Capture;
        let mut s = Snapshot { can_route: true, devices: vec![dev("a", true, 1), dev("b", false, 0), mic] };
        let original = s.clone();
        let key = s.devices[0].apps[0].key.clone();
        assert!(!move_demo(&mut s, &key, Some("mic")));
        assert!(!move_demo(&mut s, &key, Some("missing")));
        assert_eq!(s, original);
        assert!(move_demo(&mut s, &key, Some("b")));
        assert!(s.devices[0].apps.is_empty());
        let moved = s.devices[1].apps[0].clone();
        assert_eq!(moved.key.device, "b");
        assert_eq!(moved.pinned.as_deref(), Some("b"));
        assert!(move_demo(&mut s, &moved.key, None));
        assert_eq!(s, original);
    }

    #[test]
    fn visibility_keeps_one_row_per_app_and_restores_all_sessions() {
        let mut mic = dev("mic", true, 1);
        mic.flow = Flow::Capture;
        let all = Snapshot { can_route: true, devices: vec![dev("out", true, 1), mic] };
        let mut settings = Settings::default();
        let app = Source::App("0.exe".into());
        let input = Source::Device("mic".into());
        app.set_hidden(&mut settings, true);
        input.set_hidden(&mut settings, true);
        let mut saved = Settings::parse(&settings.format());
        let groups = source_groups(&all, &saved);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[2].1.len(), 1);
        assert_eq!(groups[2].1[0].0, app);
        let filtered = model::visible(&all, &saved.hidden_apps, &saved.hidden_devices);
        assert_eq!(filtered.devices.len(), 1);
        assert!(filtered.devices[0].apps.is_empty());
        input.set_hidden(&mut saved, false);
        let filtered = model::visible(&all, &saved.hidden_apps, &saved.hidden_devices);
        assert!(filtered.devices.iter().all(|d| d.apps.is_empty()));
        app.set_hidden(&mut saved, false);
        assert_eq!(model::visible(&all, &saved.hidden_apps, &saved.hidden_devices), all);
    }

    #[test]
    fn disconnected_sources_can_be_shown_without_an_audio_session() {
        let mut settings = Settings::parse("hide_device=offline\nhide_app=system\nhide_app=player.exe\n");
        let all = Snapshot::default();
        let groups = source_groups(&all, &settings);
        assert_eq!(groups.len(), 2);
        for (_, rows) in groups {
            for (source, _) in rows {
                assert!(source.hidden(&settings));
                source.set_hidden(&mut settings, false);
            }
        }
        assert!(source_groups(&all, &settings).is_empty());
    }

    #[test]
    fn default_device_first_and_inputs_hidden() {
        let mut mic = dev("mic", true, 0);
        mic.flow = Flow::Capture;
        let s = Snapshot { can_route: true, devices: vec![dev("a", false, 0), mic, dev("b", true, 0)] };
        let ids: Vec<&str> = outputs(&s).iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a"]);
    }

    #[test]
    fn height_counts_rows() {
        let mut mic = dev("mic", true, 1);
        mic.flow = Flow::Capture;
        mic.apps[0].system = true;
        let s = Snapshot { can_route: true, devices: vec![dev("a", true, 2), dev("b", false, 1), mic] };
        let outs = HEADER_ROW + 2.0 * (ITEM_ROW + ITEM_GAP) + DIVIDER + MIXER_HEADER + 3.0 * APP_ROW;
        assert_eq!(content_height(&s, false), TOP + outs + BOTTOM + FOOTER);
        let ins = DIVIDER + HEADER_ROW + (ITEM_ROW + ITEM_GAP) + DIVIDER + MIXER_HEADER + EMPTY_ROW;
        assert_eq!(content_height(&s, true), TOP + outs + ins + BOTTOM + FOOTER);
        assert_eq!(content_height(&Snapshot::default(), true), TOP + EMPTY_ROW + BOTTOM + FOOTER);
    }

    #[test]
    fn route_labels_preserve_models_and_unicode() {
        let devices =
            [dev("Headphones (WH-1000XM4 Stereo)", false, 1), dev("Headphones (WH-1000XM5 Stereo)", false, 1)];
        for (d, expected) in devices.iter().zip(["WH-1000XM4", "WH-1000XM5"]) {
            assert_eq!(route_label(&d.name, &devices, Flow::Render), expected);
        }
        let pair = [dev("Устройство А в большой комнате", false, 1), dev("Устройство Б в большой комнате", false, 1)];
        assert_ne!(route_label(&pair[0].name, &pair, Flow::Render), route_label(&pair[1].name, &pair, Flow::Render));
        assert_eq!(route_label("Аудио", &[], Flow::Render), "Аудио");
    }

    #[test]
    fn explanations_have_readable_contrast() {
        for dark in [true, false] {
            let p = Palette::new(dark, anvil_gpui::Accent::BLUE);
            assert!(anvil_gpui::palette::contrast_ratio(p.weak, p.card) >= 4.5);
        }
    }

    #[test]
    fn picker_includes_known_apps_once_without_hidden_or_system_entries() {
        let mut snapshot = Snapshot::default();
        snapshot.devices.push(dev("out", true, 2));
        let s = Settings::parse(
            "hotkey_app=0.exe\nrule.0.app=player.exe\nhotkey_app=player.exe\nduck_app=system\nduck_app=pid:4\nhide_app=hidden.exe\nduck_app=hidden.exe\n",
        );
        let apps = app_choices(&snapshot, &s);
        assert_eq!(apps.iter().map(|(exe, _)| exe.as_str()).collect::<Vec<_>>(), ["0.exe", "1.exe", "player.exe"]);
        assert!(app_choices(&Snapshot::default(), &Settings::default()).is_empty());
    }

    #[test]
    fn dropdown_navigation_stays_in_bounds() {
        assert_eq!(dropdown_step(0, 0, true), None);
        assert_eq!(dropdown_step(0, 48, false), Some(0));
        assert_eq!(dropdown_step(10, 48, true), Some(11));
        assert_eq!(dropdown_step(47, 48, true), Some(47));
        assert_eq!(dropdown_step(20, 2, false), Some(1));
    }

    #[test]
    fn muted_default_device_adds_banner() {
        let mut a = dev("a", true, 1);
        a.muted = true;
        let quiet = Snapshot { can_route: true, devices: vec![a.clone()] };
        a.muted = false;
        let loud = Snapshot { can_route: true, devices: vec![a] };
        assert_eq!(content_height(&quiet, false), content_height(&loud, false) + MUTED_ROW);
        let mut b = dev("b", false, 0);
        b.muted = true;
        let s = Snapshot { can_route: true, devices: vec![dev("a", true, 1), b] };
        assert!(default_muted(&outputs(&s)).is_none());
    }

    #[test]
    fn balance_in_words() {
        assert_eq!(balance_text(0.0), T::BalanceCenter.get());
        assert_eq!(balance_text(-0.2), format!("{} 20", T::BalanceL.get()));
        assert_eq!(balance_text(0.35), format!("{} 35", T::BalanceR.get()));
    }

    #[test]
    fn mixer_lists_default_device_apps_first() {
        let s = Snapshot { can_route: true, devices: vec![dev("a", false, 1), dev("b", true, 2)] };
        let order: Vec<&str> = mixer_apps(&outputs(&s)).iter().map(|(d, _)| d.id.as_str()).collect();
        assert_eq!(order, vec!["b", "b", "a"]);
        let mut a = dev("a", false, 1);
        let mut b = dev("b", true, 1);
        a.apps[0].system = true;
        b.apps[0].system = true;
        let s = Snapshot { can_route: true, devices: vec![a, b] };
        let order: Vec<&str> = mixer_apps(&outputs(&s)).iter().map(|(d, _)| d.id.as_str()).collect();
        assert_eq!(order, vec!["b"]);
    }

    #[test]
    fn drag_target_prefers_other_device_same_flow() {
        let bounds = vec![
            (
                "own".to_string(),
                Flow::Render,
                Bounds { origin: point(px(0.0), px(0.0)), size: anvil_gpui::gpui::size(px(100.0), px(50.0)) },
            ),
            (
                "other".to_string(),
                Flow::Render,
                Bounds { origin: point(px(0.0), px(60.0)), size: anvil_gpui::gpui::size(px(100.0), px(50.0)) },
            ),
            (
                "mic".to_string(),
                Flow::Capture,
                Bounds { origin: point(px(0.0), px(120.0)), size: anvil_gpui::gpui::size(px(100.0), px(50.0)) },
            ),
        ];
        assert_eq!(drag_target_at(&bounds, Flow::Render, "own", point(px(10.0), px(70.0))), Some("other".into()));
        assert_eq!(drag_target_at(&bounds, Flow::Render, "own", point(px(10.0), px(10.0))), None);
        assert_eq!(drag_target_at(&bounds, Flow::Render, "own", point(px(10.0), px(130.0))), None);
        assert_eq!(drag_target_at(&bounds, Flow::Capture, "mic", point(px(10.0), px(130.0))), None);
    }

    #[test]
    fn dropdown_data_keyed_by_field() {
        // Регрессия P0-1: данные нескольких dropdown не перезаписывают друг друга.
        let mut map: HashMap<String, DropdownData> = HashMap::new();
        map.insert(
            "a".into(),
            DropdownData { labels: vec!["A".into()], selected: Some(0), pick: Rc::new(|_, _, _, _| {}) },
        );
        map.insert(
            "b".into(),
            DropdownData { labels: vec!["B".into()], selected: None, pick: Rc::new(|_, _, _, _| {}) },
        );
        assert_eq!(map.get("a").unwrap().labels, vec!["A".to_string()]);
        assert_eq!(map.get("b").unwrap().labels, vec!["B".to_string()]);
    }

    #[test]
    fn dd_item_focus_key_roundtrip() {
        let key = dd_item_focus_key("rule-device-3", 17);
        assert_eq!(parse_dd_item_focus_key(&key), Some(("rule-device-3", 17)));
        assert_eq!(parse_dd_item_focus_key("dropdown:rule-device-3"), None);
        assert_eq!(parse_dd_item_focus_key("dd-item:x"), None);
    }

    #[test]
    fn gate_open_wakes_waiter() {
        let gate = Gate::new();
        let mut fut = Box::pin(gate.wait());
        use std::task::{Context as TC, Poll};
        let waker = Waker::noop();
        let mut tcx = TC::from_waker(waker);
        assert!(matches!(fut.as_mut().poll(&mut tcx), Poll::Pending));
        gate.open();
        assert!(matches!(fut.as_mut().poll(&mut tcx), Poll::Ready(())));
    }

    #[test]
    fn gate_open_before_wait_is_not_lost() {
        // Регрессия повторного открытия: просьба, пришедшая до того, как мост
        // встал на ворота, не должна теряться (уровневый dirty, не краевой).
        let gate = Gate::new();
        gate.open();
        let mut fut = Box::pin(gate.wait());
        use std::task::{Context as TC, Poll};
        let waker = Waker::noop();
        let mut tcx = TC::from_waker(waker);
        assert!(matches!(fut.as_mut().poll(&mut tcx), Poll::Ready(())));
        // И съедено: следующий полл без open — Pending.
        let mut fut2 = Box::pin(gate.wait());
        assert!(matches!(fut2.as_mut().poll(&mut tcx), Poll::Pending));
    }
}
