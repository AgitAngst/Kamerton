#!/usr/bin/env python3
"""Сравнение egui-эталона (1fb0399, 1.4.1) и GPUI-сборки Kamerton на этом ПК.

Автономный скрипт (только stdlib), проекту не нужен: запуск
    python compare-gpui.py --egui <exe> --gpui <exe> [--out DIR]
    python compare-gpui.py --self-test          # синтетика, exe не нужны

Методика (исправлена по gpui-review.md, раздел «Методика замеров»):
- ТЁПЛОЕ открытие (L-01): процесс трея стартует без KAMERTON_OPEN; окно предсоздано
  и скрыто под DWM-плащом. Открытие — синтетическим сообщением трея своему pid
  (WM_APP+1/NIN_SELECT с координатами значка из Shell_NotifyIconGetRect):
  курсор пользователя не трогается, SendInput не используется, чужой экземпляр
  не затрагивается (суффикс инстанса + только окна своего pid). Замер: закрыли
  flyout (WM_CLOSE своему окну) -> дождались скрытия -> выдержали guard 300 мс ->
  пост сообщения -> поллинг видимости без плаща шаг ~2 мс. Первое открытие после
  старта записывается отдельно (first_open), медиана последующих — warm_open.
  `--warm-mode env2` — запасной путь через KAMERTON_OPEN=2 (программный open без
  клика; не меряет клик-путь), `--warm-mode off` — без тёплого замера.
- Холодное открытие из старого скрипта удалено как метрика L-01 (осталось только
  как first_open внутри тёплого прогона).
- Повторы и чередование: snap — по одному прогону на сборку в раунде, стартует
  поочерёдно egui/gpui (AB/BA по чётности раунда); трей — `--tray-repeats` раундов
  (default 3), порядок тоже чередуется. Агрегат: медиана/min/max/IQR по повторам.
- GPU: нули НЕ отфильтровываются; возвращаются все сэмплы, медиана, доля нулей и
  имена найденных инстансов счётчика (префикс точный `pid_<pid>_` + regex);
  недоступность — явный reason, а не молчаливый None.
- PNG: настоящий декодер (фильтры None/Sub/Up/Average/Paeth, color type
  0/2/3/4/6, bit depth 8/16, проверка длины сырья и CRC чанков). «Пустой» снимок
  (1 цвет / нулевая дисперсия яркости) помечается invalid — PrintWindow-пустота
  больше не проходит молча. Interlace=1 — явный unsupported.
- Функциональные проверки — с жёсткими ожиданиями (коды выхода, шаблоны вывода);
  провал пишется в failures и даёт exit code 2. --list между сборками сравнивается
  по сортированным строкам без pid (живой звук за секунды может измениться —
  расхождение фиксируется как warning, не hard-fail).
- Окружение: все родительские KAMERTON_* вырезаются, задаются только нужные;
  settings.txt изолированной копии = "updates=0" (не дефолт! честно в conditions).
- Идентификация бинарей: SHA-256 исходного и скопированного exe (assert равенства),
  размер, mtime, версия из --version — в результатах по каждой сборке.
- Снимок окна (--flyout + KAMERTON_DEMO_MIXER): время процесса названо честно
  snap_process_seconds (холодный старт движка + кадры + PrintWindow), не «открытие».

Ограничения (печатаются в отчёт): демо-снимок не включает реальный опрос
устройств/иконок; тёплое открытие через PostMessage — не физический клик мыши
(нет hit-test шелла и анимации курсора); поллинг видимости добавляет джиттер
единиц мс; GPU-счётчики могут отсутствовать; updates=0 меняет фоновую активность.
"""

import argparse
import ctypes
import hashlib
import json
import os
import random
import re
import statistics
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from ctypes import wintypes
from pathlib import Path

try:  # консоль Windows может быть cp1252 — русские строки и JSON в отчёт не должны падать
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
dwmapi = ctypes.WinDLL("dwmapi")
psapi = ctypes.WinDLL("psapi")
shell32 = ctypes.WinDLL("shell32", use_last_error=True)

WM_CLOSE = 0x0010
WM_APP = 0x8000
WM_TRAY = WM_APP + 1          # src/tray.rs: WM_APP + 1 (совпадает egui и GPUI)
ICON_ID = 1                   # src/tray.rs
NIN_SELECT = 0x0400
DWMWA_CLOAKED = 14
REOPEN_GUARD_S = 0.35         # эталонный guard 300 мс + запас

ENUM_PROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)


# ---------- чистые помощники (тестируются синтетикой) ----------

def summarize(values):
    """Медиана/min/max/IQR по не-None значениям; пусто -> все None, n=0."""
    vals = sorted(v for v in values if v is not None)
    if not vals:
        return {"n": 0, "median": None, "min": None, "max": None, "iqr": None}
    q1 = vals[len(vals) // 4]
    q3 = vals[(3 * len(vals)) // 4]
    return {"n": len(vals), "median": statistics.median(vals),
            "min": vals[0], "max": vals[-1], "iqr": q3 - q1}


def aggregate_gpu(samples_mb, instances=None, reason=None):
    """Нули сохраняем. samples_mb: список float|None. reason — почему недоступно."""
    vals = [v for v in samples_mb if v is not None]
    if reason:
        return {"available": False, "reason": reason, "samples_mb": [],
                "median_mb": None, "zero_share": None, "instances": instances or []}
    if not vals:
        return {"available": False, "reason": "no counter samples",
                "samples_mb": [], "median_mb": None, "zero_share": None,
                "instances": instances or []}
    return {"available": True, "reason": None,
            "samples_mb": [round(v, 4) for v in vals],
            "median_mb": round(statistics.median(vals), 4),
            "zero_share": round(sum(1 for v in vals if v == 0) / len(vals), 3),
            "instances": instances or []}


def scrub_env(base=None):
    """Родительское окружение без всех KAMERTON_*; вызывающий добавляет свои явно."""
    env = {k: v for k, v in (base or os.environ).items()
           if not k.upper().startswith("KAMERTON_")}
    return env


def mask_version(text):
    return re.sub(r"Kamerton\s+\S+", "Kamerton <ver>", text or "")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


# ---------- PNG: настоящий декодер (фильтры, цветотипы, битность) ----------

def _paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    return a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)


def decode_png(data):
    """-> (width, height, rows_pixels) rows_pixels[y][x] = tuple int (по каналам).

    Поддерживает color type 0/2/3/4/6, bit depth 8/16, без интерлейса.
    Бросает ValueError с причиной на битом входе."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not png")
    pos, ihdr, idat, plte, crc_bad = 8, None, b"", b"", []
    seen_iend = False
    while pos + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + length]
        if len(body) < length:
            raise ValueError("truncated chunk")
        crc_stored, = struct.unpack(">I", data[pos + 8 + length:pos + 12 + length])
        if zlib.crc32(kind + body) & 0xFFFFFFFF != crc_stored:
            crc_bad.append(kind.decode("latin1"))
        if kind == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", body[:13])
        elif kind == b"PLTE":
            plte = body
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            seen_iend = True
            break
        pos += 12 + length
    if ihdr is None:
        raise ValueError("no IHDR")
    if not seen_iend:
        raise ValueError("no IEND (truncated?)")
    width, height, depth, ctype, _comp, _filt, interlace = ihdr
    if interlace:
        raise ValueError("interlaced png unsupported")
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}.get(ctype)
    if channels is None or depth not in (8, 16) or width <= 0 or height <= 0:
        raise ValueError(f"unsupported ihdr depth={depth} type={ctype}")
    raw = zlib.decompress(idat)
    bytes_per_sample = depth // 8
    stride = width * channels * bytes_per_sample
    bpp = max(1, channels * bytes_per_sample)
    if len(raw) != height * (stride + 1):
        raise ValueError(f"raw size {len(raw)} != expected {height * (stride + 1)}")
    rows, prev = [], bytearray(stride)
    p = 0
    for _y in range(height):
        ftype = raw[p]; p += 1
        line = bytearray(raw[p:p + stride]); p += stride
        if ftype == 0:
            pass
        elif ftype == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 0xFF
        elif ftype == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                c = prev[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + _paeth(a, prev[i], c)) & 0xFF
        else:
            raise ValueError(f"bad filter type {ftype}")
        px_row = []
        for x in range(width):
            base = x * channels * bytes_per_sample
            if depth == 8:
                px_row.append(tuple(line[base + c] for c in range(channels)))
            else:
                px_row.append(tuple(line[base + 2 * c] for c in range(channels)))
        rows.append(px_row)
        prev = line
    if ctype == 3:  # палитра -> RGB
        pal = [tuple(plte[i:i + 3]) for i in range(0, len(plte) - 2, 3)]
        rows = [[pal[px[0]] if px[0] < len(pal) else (0, 0, 0) for px in r] for r in rows]
    return width, height, rows, crc_bad


def png_stats(path):
    data = Path(path).read_bytes()
    try:
        width, height, rows, crc_bad = decode_png(data)
    except Exception as e:
        return {"ok": False, "valid": False, "reason": str(e), "bytes": len(data)}
    step_y = max(1, height // 50)
    step_x = max(1, width // 50)
    colors, lums = set(), []
    for y in range(0, height, step_y):
        for x in range(0, width, step_x):
            px = rows[y][x]
            if len(px) >= 3:
                colors.add(px[:3]); lum = 0.299 * px[0] + 0.587 * px[1] + 0.114 * px[2]
            elif len(px) == 2:
                colors.add(px); lum = float(px[0])
            else:
                colors.add(px); lum = float(px[0])
            lums.append(lum)
    sd = statistics.pstdev(lums) if len(lums) > 1 else 0.0
    flat = len(colors) <= 2 and sd < 0.5
    return {"ok": True, "valid": not flat,
            "reason": "flat/blank (<=2 colors, ~0 variance)" if flat else None,
            "width": width, "height": height, "bytes": len(data),
            "sampled_colors": len(colors), "luminance_stdev": round(sd, 3),
            "crc_bad_chunks": crc_bad}


# ---------- Windows: окна/процессы своего pid ----------

def windows_of_pid(pid):
    out = []
    def cb(hwnd, _lp):
        owner = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid:
            out.append(hwnd)
        return True
    user32.EnumWindows(ENUM_PROC(cb), 0)
    return out


def window_class(hwnd):
    buf = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, buf, 256)
    return buf.value


def is_visible(hwnd):
    return bool(user32.IsWindowVisible(hwnd))


def is_cloaked(hwnd):
    value = ctypes.c_int(0)
    size = ctypes.c_uint(ctypes.sizeof(value))
    if dwmapi.DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, ctypes.byref(value), size) != 0:
        return None
    return value.value != 0


def flyout_hwnd(pid):
    for hwnd in windows_of_pid(pid):
        if window_class(hwnd) != "KamertonTray" and is_visible(hwnd) and is_cloaked(hwnd) is False:
            return hwnd
    return None


def tray_hwnd(pid):
    for hwnd in windows_of_pid(pid):
        if window_class(hwnd) == "KamertonTray":
            return hwnd
    return None


class _Rect(ctypes.Structure):
    _fields_ = [("left", ctypes.c_long), ("top", ctypes.c_long),
                ("right", ctypes.c_long), ("bottom", ctypes.c_long)]


class _NotifyId(ctypes.Structure):
    _fields_ = [("cbSize", wintypes.UINT), ("hWnd", wintypes.HWND), ("uID", wintypes.UINT)]


def icon_center(hwnd):
    """Центр значка в трее через Shell_NotifyIconGetRect; fallback (0,0) — приложение
    само возьмёт icon_rect, а точка нужна только packs-координатой."""
    nid = _NotifyId(ctypes.sizeof(_NotifyId), hwnd, ICON_ID)
    rect = _Rect()
    if shell32.Shell_NotifyIconGetRect(ctypes.byref(nid), ctypes.byref(rect)) == 0:
        return (rect.left + rect.right) // 2, (rect.top + rect.bottom) // 2
    return 0, 0


_SIGNED16 = lambda v: ctypes.c_short(v & 0xFFFF).value


def post_tray_click(hwnd_tray):
    x, y = icon_center(hwnd_tray)
    wparam = (_SIGNED16(x) & 0xFFFF) | ((_SIGNED16(y) & 0xFFFF) << 16)
    return bool(user32.PostMessageW(hwnd_tray, WM_TRAY, wparam, NIN_SELECT))


def process_times(pid):
    handle = kernel32.OpenProcess(0x1000, False, pid)
    if not handle:
        return None
    try:
        times = (wintypes.FILETIME * 4)()
        if not kernel32.GetProcessTimes(handle, ctypes.byref(times[0]), ctypes.byref(times[1]),
                                        ctypes.byref(times[2]), ctypes.byref(times[3])):
            return None
        def ft(ft_):
            return (ft_.dwHighDateTime << 32 | ft_.dwLowDateTime) / 1e7
        return ft(times[2]) + ft(times[3])
    finally:
        kernel32.CloseHandle(handle)


class ProcessMemoryCounters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]


def memory_mb(pid):
    handle = kernel32.OpenProcess(0x1000, False, pid)
    if not handle:
        return None
    try:
        c = ProcessMemoryCounters()
        c.cb = ctypes.sizeof(c)
        if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(c), c.cb):
            return None
        return {"working_set_mb": c.WorkingSetSize / 1e6, "private_mb": c.PagefileUsage / 1e6}
    finally:
        kernel32.CloseHandle(handle)


def _gpu_counter(pid, counter, samples, scale, kind):
    """Один счётчик по своему pid: итерация по НАБОРАМ (Get-Counter возвращает
    PerformanceCounterSampleSet[], у каждого свой CounterSamples). Нет инстансов
    своего pid ни в одном наборе -> unavailable с явной причиной, а не нули."""
    pat = "pid_%d_" % pid
    cmd = ("$s=Get-Counter '%s' -SampleInterval 1 -MaxSamples %d -ErrorAction Stop; "
           "foreach($set in $s){ "
           "$m=@($set.CounterSamples | Where-Object { $_.InstanceName -match '^%s' }); "
           "if($m.Count -eq 0){ Write-Output '#none' } else { "
           "$v=($m | Measure-Object -Property CookedValue -Sum).Sum; Write-Output $v; "
           "$m | ForEach-Object { Write-Output ('#inst '+$_.InstanceName) } } }"
           % (counter, samples, pat))
    try:
        r = subprocess.run(["powershell", "-NoProfile", "-Command", cmd],
                           capture_output=True, text=True, timeout=60)
    except Exception as e:
        return aggregate_gpu([], reason=f"powershell: {e}")
    if r.returncode != 0:
        return aggregate_gpu([], reason=(r.stderr or "Get-Counter failed")[-300:])
    vals, insts, saw_none = [], [], False
    for line in (r.stdout or "").splitlines():
        line = line.strip()
        if line == "#none":
            saw_none = True
        elif line.startswith("#inst "):
            name = line[6:]
            if re.match(r"pid_%d_\d+(_|$)" % pid, name) and name not in insts:
                insts.append(name)
        elif line:
            try:
                vals.append(float(line) / scale)
            except ValueError:
                pass
    if not insts:
        return aggregate_gpu([], reason=f"no instances for pid in {kind} counter"
                             + (" (all samples #none)" if saw_none else ""))
    return aggregate_gpu(vals, instances=insts)


def gpu_measure(pid, samples=3):
    """GPU отдельно: память (Local Usage, MB) и нагрузка (Engine Utilization, %).
    Нули внутри найденных инстансов — настоящие нули и сохраняются; нет инстансов — unavailable."""
    return {
        "memory": _gpu_counter(pid, "\\GPU Process Memory(*)\\Local Usage", samples, 1e6, "Local Usage"),
        "engine": _gpu_counter(pid, "\\GPU Engine(*)\\Utilization Percentage", samples, 1.0, "Utilization Percentage"),
    }


def pid_running(pid):
    """Жив ли процесс: GetExitCodeProcess == STILL_ACTIVE (259).
    os.kill(pid, 0) на Windows завершённый процесс не отличает (проверено) — не использовать."""
    handle = kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not handle:
        return False
    try:
        code = wintypes.DWORD(0)
        if not kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
            return False
        return code.value == 259  # STILL_ACTIVE
    finally:
        kernel32.CloseHandle(handle)


def stop_pid(pid, timeout=10):
    """WM_CLOSE только окнам своего pid, taskkill — только своему pid."""
    for hwnd in windows_of_pid(pid):
        user32.PostMessageW(hwnd, WM_CLOSE, None, None)
    deadline = time.time() + timeout
    while time.time() < deadline:
        if not pid_running(pid):
            return True
        time.sleep(0.1)
    subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True, timeout=15)
    deadline = time.time() + 5
    while time.time() < deadline:
        if not pid_running(pid):
            return True
        time.sleep(0.1)
    return False


# ---------- изоляция ----------

def setup_isolated(exe_path, workdir: Path, suffix: str, settings_text="updates=0\n"):
    workdir.mkdir(parents=True, exist_ok=True)
    exe = workdir / "kamerton.exe"
    exe.write_bytes(Path(exe_path).read_bytes())
    assert sha256_file(exe) == sha256_file(exe_path), "copy hash mismatch"
    (workdir / "settings.txt").write_text(settings_text, encoding="utf-8")
    env = scrub_env()
    env["KAMERTON_INSTANCE_SUFFIX"] = suffix
    return exe, env


def binary_info(src_exe, copied_exe, version_text=None):
    p = Path(src_exe)
    return {"source": str(p), "sha256": sha256_file(p), "copied_sha256": sha256_file(copied_exe),
            "bytes": p.stat().st_size, "mtime": p.stat().st_mtime,
            "version_output": (version_text or "").strip()}


# ---------- CLI-проверки с жёсткими ожиданиями ----------

def run_cli(exe, args, env, timeout=30):
    started = time.perf_counter()
    try:
        r = subprocess.run([str(exe), *args], capture_output=True, text=True, timeout=timeout, env=env)
        return {"args": args, "exit": r.returncode, "seconds": round(time.perf_counter() - started, 3),
                "stdout": r.stdout or "", "stderr_tail": (r.stderr or "")[-200:]}
    except subprocess.TimeoutExpired:
        return {"args": args, "exit": None, "seconds": round(time.perf_counter() - started, 3),
                "stdout": "", "stderr_tail": "timeout"}


def functional_checks(exe, env):
    """Возвращает (checks, failures[]). --list сам по себе между сборками не assert'ится
    (сравнивается отдельно в main как cross-check с учётом живого звука)."""
    c, fails = {}, []
    def expect(name, args, ok_fn, timeout=30):
        r = run_cli(exe, args, env, timeout=timeout)
        r["ok"] = bool(ok_fn(r))
        if not r["ok"]:
            fails.append(f"{name}: exit={r['exit']} stderr={r['stderr_tail']!r} out={r['stdout'][-160:]!r}")
        c[name] = r
    expect("help", ["--help"], lambda r: r["exit"] == 0 and "--list" in r["stdout"])
    expect("version", ["--version"], lambda r: r["exit"] == 0 and re.match(r"Kamerton \d+\.\d+\.\d+", r["stdout"].strip()) is not None)
    expect("list", ["--list"], lambda r: r["exit"] == 0 and "[out]" in r["stdout"])
    expect("get_default", ["--get", "default"],
           lambda r: r["exit"] == 0 and re.search(r"volume\s*\d+%", r["stdout"]) is not None)
    expect("get_missing", ["--get", "no-such-target-zzz"], lambda r: r["exit"] == 3)
    expect("set_bad_volume", ["--set", "default", "150"], lambda r: r["exit"] == 2)
    expect("watch_2s", ["--watch", "--for", "2"],
           lambda r: r["exit"] == 0 and "watching, Ctrl+C to stop" in r["stdout"]
           and "stopped, subscriptions left: 0" in r["stdout"], timeout=15)
    for r in c.values():
        r.pop("stdout", None) if r["args"] != ["--list"] else None
    return c, fails


def list_lines_normalized(stdout):
    lines = []
    for ln in (stdout or "").splitlines():
        ln = re.sub(r"\(pid [^)]*\)", "(pid <n>)", ln.strip())
        if ln:
            lines.append(ln)
    return sorted(lines)


# ---------- снимок (честно: время процесса, не открытие) ----------

def snap_one(label, exe, env, workdir: Path, idx):
    out = workdir / f"snap-{label}-{idx}.png"
    run_env = dict(env)
    run_env["KAMERTON_SNAP"] = str(out)
    run_env["KAMERTON_DEMO_MIXER"] = "1"
    started = time.perf_counter()
    try:
        r = subprocess.run([str(exe), "--flyout"], capture_output=True, text=True,
                           timeout=30, env=run_env, cwd=str(workdir))
    except subprocess.TimeoutExpired:
        return {"ok": False, "reason": "timeout"}
    elapsed = time.perf_counter() - started
    if r.returncode != 0 or not out.is_file():
        return {"ok": False, "reason": f"exit={r.returncode} png={out.is_file()} err={(r.stderr or '')[-200:]}"}
    png = png_stats(out)
    return {"ok": png.get("valid", False), "snap_process_seconds": round(elapsed, 3), "png": png}


# ---------- тёплое открытие и прогон трея ----------

def wait_hidden(pid, timeout=5):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if flyout_hwnd(pid) is None:
            return True
        time.sleep(0.01)
    return False


def close_flyout(pid):
    # Только главное окно flyout (Zed::Window): WM_CLOSE служебному окну платформы
    # GPUI (Zed::PlatformWindow, hidden top-level) уничтожает его, и диспетчер
    # foreground-задач мёртв навсегда — повторные открытия висят в OPENING.
    # Доказано пробой probe_poison (gpui-memory-reopen): окно платформы пропадает.
    for hwnd in windows_of_pid(pid):
        if window_class(hwnd) == "Zed::Window":
            user32.PostMessageW(hwnd, WM_CLOSE, None, None)


def wait_tray_window(pid, timeout=15):
    deadline = time.time() + timeout
    while time.time() < deadline:
        h = tray_hwnd(pid)
        if h:
            return h
        time.sleep(0.01)
    return None


def warm_open_once(pid, tray_hwnd_, is_first):
    """WM_CLOSE -> hidden -> guard -> PostMessage трея -> visible&!cloaked. -> секунды|None"""
    if not is_first:
        close_flyout(pid)
        if not wait_hidden(pid):
            return None, "window did not hide"
        time.sleep(REOPEN_GUARD_S)
    t0 = time.perf_counter()
    if not post_tray_click(tray_hwnd_):
        return None, "PostMessage to tray failed"
    deadline = time.time() + 10
    while time.time() < deadline:
        if flyout_hwnd(pid):
            return time.perf_counter() - t0, None
        time.sleep(0.002)
    return None, "timeout waiting visible flyout"


def measure_tray(label, exe, env, workdir: Path, idle_seconds=10, open_idle_seconds=5,
                 warm_repeats=3, warm_mode="post", cold_first=True):
    run_env = dict(env)
    if warm_mode == "env2":
        run_env["KAMERTON_OPEN"] = "2"   # программные открытия через 2с/4с, тёплый замер ниже — env-путь
    started = time.perf_counter()
    proc = subprocess.Popen([str(exe)], env=run_env, cwd=str(workdir),
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    pid = proc.pid
    result = {"pid": pid, "warm_mode": warm_mode, "failures": []}
    try:
        th = wait_tray_window(pid)
        result["tray_ready_seconds"] = round(time.perf_counter() - started, 3) if th else None
        if not th:
            result["failures"].append("tray window never appeared")
            return result
        # --- тёплое открытие ---
        warms = []
        if warm_mode == "post":
            for i in range(warm_repeats):
                secs, err = warm_open_once(pid, th, is_first=(i == 0))
                if secs is None:
                    result["failures"].append(f"warm[{i}]: {err}")
                    break
                warms.append(round(secs, 4))
        elif warm_mode == "env2":
            # KAMERTON_OPEN=2 сам открывает окно дважды (2с и 4с). Меряем оба
            # появления поллингом; клик-путь тут НЕ проверяется — честно в отчёте.
            seen = 0
            deadline = time.time() + 12
            was = False
            while time.time() < deadline and seen < 2:
                vis = flyout_hwnd(pid) is not None
                if vis and not was:
                    seen += 1
                    warms.append(None)  # точное t0 клика нет — только факт появления
                was = vis
                time.sleep(0.002)
            if len(warms) < 2:
                result["failures"].append(f"env2: appeared {len(warms)}/2 times")
            warms = []  # секунд нет — помечаем только фактом в failures/примечании
            result["warm_env2_appearances"] = seen
        result["warm_opens_seconds"] = warms
        result["first_open_seconds"] = warms[0] if warms else None
        result["warm_open"] = summarize(warms[1:]) if len(warms) > 1 else summarize(warms)
        # --- покой открытого окна (CPU/RAM) ---
        if flyout_hwnd(pid) is None:
            secs, err = warm_open_once(pid, th, is_first=True)
            if secs is None:
                result["failures"].append(f"reopen for open-window sample: {err}")
        cpu0, t0 = process_times(pid), time.perf_counter()
        mems = []
        end = time.time() + open_idle_seconds
        while time.time() < end:
            m = memory_mb(pid)
            if m:
                mems.append(m)
            time.sleep(1)
        cpu1 = process_times(pid)
        result["open_window"] = {
            "cpu_seconds_per_second": ((cpu1 - cpu0) / (time.perf_counter() - t0)) if cpu0 is not None and cpu1 is not None else None,
            "working_set_mb": (summarize([m["working_set_mb"] for m in mems])["median"]),
            "private_mb": (summarize([m["private_mb"] for m in mems])["median"])}
        # --- второй экземпляр (тот же суффикс) должен выйти сам ---
        close_flyout(pid)
        if not wait_hidden(pid):
            result["failures"].append("flyout did not hide before second-instance check")
        time.sleep(0.5)
        second = subprocess.run([str(exe)], capture_output=True, timeout=10, env=run_env, cwd=str(workdir))
        result["second_instance_exit"] = second.returncode
        if second.returncode != 0:
            result["failures"].append(f"second instance exit={second.returncode}")
        # --- покой трея + GPU (нули как есть) ---
        time.sleep(1)
        cpu0, t0 = process_times(pid), time.perf_counter()
        mems = []
        end = time.time() + idle_seconds
        while time.time() < end:
            m = memory_mb(pid)
            if m:
                mems.append(m)
            time.sleep(1)
        cpu1 = process_times(pid)
        elapsed = time.perf_counter() - t0
        result["tray_idle"] = {
            "cpu_seconds_per_second": ((cpu1 - cpu0) / elapsed) if cpu0 is not None and cpu1 is not None else None,
            "working_set_mb": (summarize([m["working_set_mb"] for m in mems])["median"]),
            "private_mb": (summarize([m["private_mb"] for m in mems])["median"])}
        result["gpu"] = gpu_measure(pid)
    finally:
        result["stopped"] = stop_pid(pid)
        result.pop("pid", None)
    return result


def alternate_order(labels, round_idx):
    return list(labels) if round_idx % 2 == 0 else list(reversed(labels))


def aggregate_tray(runs):
    def col(getter):
        return summarize([getter(r) for r in runs])
    return {
        "tray_ready_seconds": col(lambda r: r.get("tray_ready_seconds")),
        "first_open_seconds": col(lambda r: r.get("first_open_seconds")),
        "warm_open_seconds": col(lambda r: (r.get("warm_open") or {}).get("median")),
        "open_cpu": col(lambda r: (r.get("open_window") or {}).get("cpu_seconds_per_second")),
        "open_private_mb": col(lambda r: (r.get("open_window") or {}).get("private_mb")),
        "idle_cpu": col(lambda r: (r.get("tray_idle") or {}).get("cpu_seconds_per_second")),
        "idle_private_mb": col(lambda r: (r.get("tray_idle") or {}).get("private_mb")),
        "gpu_median_mb": col(lambda r: ((r.get("gpu") or {}).get("memory") or {}).get("median_mb")),
        "gpu_engine_median_pct": col(lambda r: ((r.get("gpu") or {}).get("engine") or {}).get("median_mb")),
        "gpu_available_runs": sum(1 for r in runs if ((r.get("gpu") or {}).get("memory") or {}).get("available")),
        "failures": [f for r in runs for f in r.get("failures", [])],
    }


# ---------- синтетический self-test ----------

def _chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(
        ">I", zlib.crc32(kind + body) & 0xFFFFFFFF)


def _encode_png(width, height, rows_px, filter_types):
    """rows_px: список строк tuple RGB. Кодирует с заданными фильтрами строк (0..4)."""
    def filt(ftype, cur, prev):
        out = bytearray(len(cur))
        for i, v in enumerate(cur):
            a = cur[i - 3] if i >= 3 else 0
            b = prev[i] if prev else 0
            c = prev[i - 3] if (prev and i >= 3) else 0
            pred = {0: 0, 1: a, 2: b, 3: (a + b) >> 1, 4: _paeth(a, b, c)}[ftype]
            out[i] = (v - pred) & 0xFF
        return bytes(out)
    raw, prev = b"", None
    for y, row in enumerate(rows_px):
        cur = bytes(v for px in row for v in px)
        ft = filter_types[y % len(filter_types)]
        raw += bytes([ft]) + filt(ft, cur, prev)
        prev = cur
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + _chunk(b"IHDR", ihdr)
            + _chunk(b"IDAT", zlib.compress(raw)) + _chunk(b"IEND", b""))


def self_test(outdir: Path):
    outdir.mkdir(parents=True, exist_ok=True)
    fails = []
    def check(name, cond, extra=""):
        print(("PASS " if cond else "FAIL ") + name + (f" {extra}" if extra and not cond else ""))
        if not cond:
            fails.append(name)
    # PNG: все фильтры, градиент
    W, H = 64, 40
    rows = [[(x * 4 % 256, y * 6 % 256, (x + y) % 256) for x in range(W)] for y in range(H)]
    p = outdir / "grad.png"
    p.write_bytes(_encode_png(W, H, rows, [0, 1, 2, 3, 4]))
    w, h, dec, _ = decode_png(p.read_bytes())
    check("png filters roundtrip", (w, h) == (W, H) and dec[7][11] == rows[7][11] and dec[39][63] == rows[39][63])
    st = png_stats(p)
    check("png gradient valid", st["ok"] and st["valid"] and st["sampled_colors"] > 10, str(st))
    # PNG: пустой (один цвет) — обязан помечаться invalid
    p2 = outdir / "blank.png"
    p2.write_bytes(_encode_png(32, 32, [[(10, 10, 10)] * 32 for _ in range(32)], [0]))
    st2 = png_stats(p2)
    check("png blank detected", st2["ok"] and not st2["valid"], str(st2))
    # PNG: битый zlib / обрезка
    p3 = outdir / "cut.png"
    p3.write_bytes(p.read_bytes()[:60])
    check("png truncated rejected", not png_stats(p3)["ok"])
    # GPU агрегат: нули не выбрасываются, медиана честная
    g = aggregate_gpu([0.0, 0.0, 12.0])
    check("gpu zeros kept", g["available"] and g["median_mb"] == 0.0 and g["zero_share"] == 0.667, str(g))
    g2 = aggregate_gpu([], reason="no counter")
    check("gpu unavailable explicit", not g2["available"] and g2["reason"] == "no counter")
    # summarize / env / version mask
    s = summarize([1.0, None, 3.0, 2.0])
    check("summarize", s["n"] == 3 and s["median"] == 2.0 and s["min"] == 1.0)
    e = scrub_env({"KAMERTON_OPEN": "1", "KAMERTON_FOO": "x", "PATH": "p"})
    check("env scrub", "KAMERTON_OPEN" not in e and "KAMERTON_FOO" not in e and e["PATH"] == "p")
    check("version mask", mask_version("Kamerton 1.5.0\n") == "Kamerton <ver>\n")
    # чередование AB/BA
    check("alternation", alternate_order(["a", "b"], 0) == ["a", "b"]
          and alternate_order(["a", "b"], 1) == ["b", "a"])
    print("SELF-TEST", "FAILED: " + ", ".join(fails) if fails else "OK")
    return 1 if fails else 0


# ---------- main ----------

LIMITS = [
    "snap_process_seconds = старт процесса -> self-exit после снимка (холодный движок + кадры + PrintWindow), НЕ открытие окна;",
    "демо-снимок KAMERTON_DEMO_MIXER подменяет snapshot: без реального опроса устройств/иконок (одинаково для обеих сборок);",
    "тёплое открытие в режиме post: PostMessage своего pid, без физического клика и hit-test шелла; в env2 клик не проверяется вообще;",
    "поллинг видимости ~2 мс добавляет джиттер единиц мс к warm_open (для миллисекундных значений важен порядок, не абсолют);",
    "GPU: медиана включает нули; available=false + reason = счётчик недоступен (не «0 MB»);",
    "settings.txt изолированных копий: updates=0 (не дефолтные настройки) — одинаково для обеих сборок;",
    "CPU покоя трея включает фоновую работу (обновления выключены, но таймеры/стоп-воркеры могут давать вклад).",
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--egui")
    ap.add_argument("--gpui")
    ap.add_argument("--out", default=str(Path(__file__).resolve().parents[2] / "kamerton-scratch" / "gpui" / "compare"))
    ap.add_argument("--repeats", type=int, default=7, help="snap повторов на сборку")
    ap.add_argument("--tray-repeats", type=int, default=3)
    ap.add_argument("--idle", type=int, default=10)
    ap.add_argument("--open-idle", type=int, default=5)
    ap.add_argument("--warm-mode", choices=["post", "env2", "off"], default="post")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--self-test-out", default=None)
    args = ap.parse_args()

    if args.self_test:
        out = Path(args.self_test_out) if args.self_test_out else Path(tempfile.mkdtemp(prefix="cmp-selftest-"))
        return self_test(out)

    if not args.egui or not args.gpui:
        ap.error("--egui and --gpui are required (or use --self-test)")

    outdir = Path(args.out)
    outdir.mkdir(parents=True, exist_ok=True)
    labels = [("egui-1.4.1", args.egui), ("gpui-1.5.0", args.gpui)]
    results = {"conditions": {
        "note": "isolated portable copies (settings.txt=updates=0 next to exe), per-run instance suffix, "
                "owner instance untouched, cursor untouched, audio read-only checks only",
        "settings_txt": "updates=0", "repeats_snap": args.repeats,
        "tray_repeats": args.tray_repeats, "idle_seconds": args.idle,
        "open_idle_seconds": args.open_idle, "warm_mode": args.warm_mode,
        "env_scrubbed": "all parent KAMERTON_* removed; only SUFFIX/SNAP/DEMO/OPEN set explicitly"},
        "builds": {}, "failures": [], "warnings": [], "limits": LIMITS}

    prepared, versions, list_out = {}, {}, {}
    for label, exe_path in labels:
        suffix = f"cmp{label.split('-')[0]}{int(time.time()) % 100000}"
        workdir = outdir / label
        exe, env = setup_isolated(exe_path, workdir, suffix)
        prepared[label] = (exe, env, workdir, exe_path)
        print(f"=== {label}: {exe_path} sha256={sha256_file(exe_path)[:12]}…")

    # функциональные проверки (по разу на сборку)
    entries = {}
    for label, _ in labels:
        exe, env, workdir, src = prepared[label]
        checks, fails = functional_checks(exe, env)
        ver = run_cli(exe, ["--version"], env)
        versions[label] = ver["stdout"].strip()
        list_out[label] = list_lines_normalized(checks["list"]["stdout"]
                                                if "stdout" in checks["list"] else "")
        entries[label] = {"binary": binary_info(src, exe, ver["stdout"]),
                          "functional": checks, "functional_failures": fails,
                          "snap_runs": [], "tray_runs": []}
        results["failures"].extend(f"{label}/{f}" for f in fails)

    # --list кросс-сравнение (warning при расхождении: живой звук мог измениться)
    if list_out["egui-1.4.1"] != list_out["gpui-1.5.0"]:
        results["warnings"].append("--list normalized lines differ between builds "
                                   "(live audio may have changed; inspect results if persistent)")

    # снимок: раунды с чередующимся стартом
    for i in range(args.repeats):
        for label in alternate_order([l for l, _ in labels], i):
            exe, env, workdir, _src = prepared[label]
            r = snap_one(label, exe, env, workdir, i)
            entries[label]["snap_runs"].append(r)
            if not r["ok"]:
                results["failures"].append(f"{label} snap[{i}]: {r.get('reason') or r.get('png')}")

    # трей: раунды с чередующимся порядком; суффикс — на прогон (нет коллизий после краша)
    for rnd in range(args.tray_repeats):
        for label in alternate_order([l for l, _ in labels], rnd):
            exe, env0, workdir, _src = prepared[label]
            env = dict(env0)
            env["KAMERTON_INSTANCE_SUFFIX"] = f"cmp{label.split('-')[0]}{rnd}{int(time.time()) % 100000}"
            r = measure_tray(label, exe, env, workdir, idle_seconds=args.idle,
                             open_idle_seconds=args.open_idle,
                             warm_mode=args.warm_mode)
            entries[label]["tray_runs"].append(r)
            results["failures"].extend(f"{label} tray[{rnd}]: {f}" for f in r.get("failures", []))
            if r.get("stopped") is False:
                results["failures"].append(f"{label} tray[{rnd}]: process did not stop")

    for label, _ in labels:
        e = entries[label]
        e["snap_agg"] = summarize([r.get("snap_process_seconds") for r in e["snap_runs"]])
        e["tray_agg"] = aggregate_tray(e["tray_runs"])
        results["builds"][label] = e
        print(f"--- {label} {versions.get(label)}")
        print(json.dumps({"snap_agg": e["snap_agg"], "tray_agg": e["tray_agg"]},
                         ensure_ascii=False, indent=1))
        if not e["tray_agg"]["gpu_available_runs"]:
            print(f"GPU {label}: НЕ измерен (счётчик недоступен во всех прогонах)")

    (outdir / "results.json").write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")
    print("written:", outdir / "results.json")
    print("LIMITS:")
    for ln in LIMITS:
        print(" -", ln)
    if results["failures"]:
        print("FAILURES (%d):" % len(results["failures"]))
        for f in results["failures"]:
            print(" !", f)
        return 2
    print("ALL CHECKS PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
