#!/usr/bin/env python3
"""Профилирование памяти трея Kamerton по жизненному циклу (только stdlib).

Запуск: python profile-gpui-memory.py --exe <exe> --label baseline [--out DIR] [--cycles 10]
Изолированная копия (settings.txt updates=0 рядом, суффикс инстанса на прогон),
экземпляр владельца и курсор не трогаются; звук только читается (открытия окна).

Этапы: покой трея до открытия -> первое открытие -> окно открыто ->
скрытие -> пауза после скрытия -> серия открытий -> финальная пауза.
Каждый замер: private bytes (PagefileUsage), working set, peak WS,
handles/threads/GDI/USER, разбивка VirtualQueryEx (committed/reserved по
MEM_PRIVATE/MAPPED/IMAGE + топ mapped-файлов), CPU за интервал между замерами.
"""
import argparse
import ctypes
import hashlib
import importlib.util
import json
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
spec = importlib.util.spec_from_file_location("cmp", Path(__file__).with_name("compare-gpui.py"))
cmp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cmp)

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi", use_last_error=True)
user32 = ctypes.WinDLL("user32", use_last_error=True)

GR_GDIOBJECTS, GR_USEROBJECTS = 0, 1
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
PROCESS_QUERY_INFORMATION = 0x0400
PROCESS_VM_READ = 0x0010

MEM_COMMIT, MEM_RESERVE, MEM_FREE = 0x1000, 0x2000, 0x10000
MEM_PRIVATE, MEM_MAPPED, MEM_IMAGE = 0x20000, 0x40000, 0x1000000
PAGE_NOACCESS = 0x01


class MBI(ctypes.Structure):
    _fields_ = [("BaseAddress", ctypes.c_void_p), ("AllocationBase", ctypes.c_void_p),
                ("AllocationProtect", ctypes.c_uint32), ("__pad", ctypes.c_uint32),
                ("RegionSize", ctypes.c_size_t),
                ("State", ctypes.c_uint32), ("Protect", ctypes.c_uint32), ("Type", ctypes.c_uint32)]


class PMCEx(ctypes.Structure):
    _fields_ = [("cb", ctypes.c_uint32), ("PageFaultCount", ctypes.c_uint32),
                ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t),
                ("PrivateUsage", ctypes.c_size_t)]


def vad_breakdown(handle):
    """VirtualQueryEx по всему адресному пространству: committed/reserved по типам."""
    out = {}
    mapped = {}
    addr = 0
    mbi = MBI()
    while addr < 0x7FFF_FFFFFFFF:
        n = kernel32.VirtualQueryEx(handle, ctypes.c_void_p(addr), ctypes.byref(mbi), ctypes.sizeof(mbi))
        if n == 0:
            break
        size = mbi.RegionSize or 0x1000
        key = {MEM_PRIVATE: "private", MEM_MAPPED: "mapped", MEM_IMAGE: "image"}.get(mbi.Type, "free/other")
        d = out.setdefault(key, {"commit_mb": 0.0, "reserve_mb": 0.0, "regions": 0})
        d["regions"] += 1
        if mbi.State == MEM_COMMIT:
            d["commit_mb"] += size / 1e6
        elif mbi.State == MEM_RESERVE:
            d["reserve_mb"] += size / 1e6
        if mbi.Type == MEM_MAPPED and mbi.State == MEM_COMMIT and mbi.AllocationBase:
            buf = ctypes.create_unicode_buffer(1024)
            psapi.GetMappedFileNameW(handle, ctypes.c_void_p(mbi.AllocationBase & 0xFFFF_FFFF_FFFF_FFFF), buf, 1024)
            name = buf.value or "?"
            m = mapped.setdefault(name, {"commit_mb": 0.0, "regions": 0})
            m["commit_mb"] += size / 1e6
            m["regions"] += 1
        addr = (mbi.BaseAddress or addr) + size
    for d in out.values():
        d["commit_mb"] = round(d["commit_mb"], 3)
        d["reserve_mb"] = round(d["reserve_mb"], 3)
    top = sorted(mapped.items(), key=lambda kv: -kv[1]["commit_mb"])[:12]
    return {"by_type": out, "top_mapped": [{"file": k, **{kk: round(vv, 3) if isinstance(vv, float) else vv for kk, vv in v.items()}} for k, v in top]}


def sample(pid, handle, prev_cpu, prev_t):
    c = PMCEx()
    c.cb = ctypes.sizeof(c)
    psapi.GetProcessMemoryInfo(handle, ctypes.byref(c), c.cb)
    cpu = cmp.process_times(pid)
    now = time.perf_counter()
    s = {
        "t": round(now - START_T0, 3),
        "private_mb": round(c.PrivateUsage / 1e6, 3),
        "pagefile_mb": round(c.PagefileUsage / 1e6, 3),
        "ws_mb": round(c.WorkingSetSize / 1e6, 3),
        "peak_ws_mb": round(c.PeakWorkingSetSize / 1e6, 3),
        "peak_private_mb": round(c.PeakPagefileUsage / 1e6, 3),
        "faults": c.PageFaultCount,
        "handles": None, "threads": None, "gdi": None, "user": None,
        "cpu_per_s": None,
        "vad": vad_breakdown(handle),
    }
    hc = ctypes.c_uint32(0)
    if kernel32.GetProcessHandleCount(handle, ctypes.byref(hc)):
        s["handles"] = hc.value
    # число потоков — через снимок в вызывающем коде нельзя (нужен pid); считаем тут
    s["threads"] = thread_count(pid)
    s["gdi"] = user32.GetGuiResources(handle, GR_GDIOBJECTS)
    s["user"] = user32.GetGuiResources(handle, GR_USEROBJECTS)
    if prev_cpu is not None and cpu is not None and now > prev_t:
        s["cpu_per_s"] = round((cpu - prev_cpu) / (now - prev_t), 4)
    return s, cpu, now


def thread_count(pid):
    import ctypes as C
    TH32CS_SNAPTHREAD = 0x4

    class TE32(C.Structure):
        _fields_ = [("dwSize", C.c_uint32), ("cntUsage", C.c_uint32), ("th32ThreadID", C.c_uint32),
                    ("th32OwnerProcessID", C.c_uint32), ("tpBasePri", C.c_long), ("tpDeltaPri", C.c_long),
                    ("dwFlags", C.c_uint32)]

    snap = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)
    if not snap or snap == C.c_void_p(-1).value:
        return None
    te = TE32()
    te.dwSize = C.sizeof(te)
    n = 0
    if kernel32.Thread32First(snap, C.byref(te)):
        while True:
            if te.th32OwnerProcessID == pid:
                n += 1
            if not kernel32.Thread32Next(snap, C.byref(te)):
                break
    kernel32.CloseHandle(snap)
    return n


START_T0 = time.perf_counter()


def main():
    global START_T0
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", required=True)
    ap.add_argument("--label", default="run")
    ap.add_argument("--out", default=str(Path(__file__).resolve().parents[2] / "kamerton-scratch" / "gpui" / "profile"))
    ap.add_argument("--cycles", type=int, default=10)
    ap.add_argument("--pause-after-hide", type=float, default=20.0)
    ap.add_argument("--final-pause", type=float, default=20.0)
    args = ap.parse_args()
    START_T0 = time.perf_counter()

    outdir = Path(args.out) / args.label
    outdir.mkdir(parents=True, exist_ok=True)
    suffix = f"prof{int(time.time()) % 100000}"
    workdir = outdir / "work"
    exe, env = cmp.setup_isolated(args.exe, workdir, suffix)
    sha = hashlib.sha256(Path(args.exe).read_bytes()).hexdigest()
    res = {"label": args.label, "exe": str(args.exe), "sha256": sha,
           "bytes": Path(args.exe).stat().st_size, "stages": [], "failures": []}

    proc = subprocess.Popen([str(exe)], env=env, cwd=str(workdir),
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    pid = proc.pid
    res["pid"] = pid
    handle = kernel32.OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, False, pid)
    prev_cpu, prev_t = None, None
    try:
        th = cmp.wait_tray_window(pid, timeout=20)
        if not th:
            res["failures"].append("tray window never appeared")
            return finish(res, outdir, handle, pid)

        def take(stage, extra=None):
            nonlocal prev_cpu, prev_t
            s, prev_cpu, prev_t = sample(pid, handle, prev_cpu, prev_t)
            s["stage"] = stage
            if extra:
                s.update(extra)
            res["stages"].append(s)
            v = res["stages"][-1]["vad"]["by_type"]
            print(f"[{stage}] priv={s['private_mb']:.2f} ws={s['ws_mb']:.2f} "
                  f"privCommit={v.get('private', {}).get('commit_mb')} "
                  f"mapCommit={v.get('mapped', {}).get('commit_mb')} "
                  f"imgCommit={v.get('image', {}).get('commit_mb')} "
                  f"thr={s['threads']} gdi={s['gdi']} cpu/s={s['cpu_per_s']}", flush=True)
            return s

        # --- покой трея до открытия (окно предсоздано скрытым) ---
        time.sleep(2)
        take("tray_early")
        time.sleep(3)
        take("tray_settled_5s")
        time.sleep(5)
        take("tray_settled_10s")
        modules_before = module_names(handle)

        # --- первое открытие ---
        t0 = time.perf_counter()
        assert cmp.post_tray_click(th), "post failed"
        deadline = time.time() + 15
        while time.time() < deadline and cmp.flyout_hwnd(pid) is None:
            time.sleep(0.002)
        first_open = time.perf_counter() - t0
        res["first_open_s"] = round(first_open, 4)
        print(f"first_open={first_open:.3f}s", flush=True)
        time.sleep(2)
        take("open_first_2s", {"open_latency_s": res["first_open_s"]})
        time.sleep(3)
        take("open_idle_5s")
        modules_open = module_names(handle)

        # --- скрытие и пауза ---
        cmp.close_flyout(pid)
        if not cmp.wait_hidden(pid):
            res["failures"].append("did not hide after first close")
        time.sleep(1)
        take("hidden_1s")
        time.sleep(args.pause_after_hide - 1)
        take("hidden_after_pause")

        # --- серия открытий ---
        warms = []
        for i in range(args.cycles):
            secs, err = cmp.warm_open_once(pid, th, is_first=False)
            if secs is None:
                res["failures"].append(f"cycle[{i}]: {err}")
                break
            warms.append(round(secs, 4))
            cmp.close_flyout(pid)
            if not cmp.wait_hidden(pid):
                res["failures"].append(f"cycle[{i}]: did not hide")
                break
            time.sleep(cmp.REOPEN_GUARD_S)
        res["warm_opens_s"] = warms
        res["warm_median_s"] = cmp.summarize(warms)["median"]
        print(f"warm_opens={warms} median={res['warm_median_s']}", flush=True)
        take("hidden_after_series")

        # --- финальная пауза: рост? ---
        time.sleep(args.final_pause)
        take("hidden_final_pause")
        res["modules_before_open"] = modules_before
        res["modules_open"] = modules_open
        res["modules_after"] = module_names(handle)
    finally:
        res["stopped"] = cmp.stop_pid(pid)
        if handle:
            kernel32.CloseHandle(handle)
    return finish(res, outdir, None, pid)


def module_names(handle):
    mods = (ctypes.c_void_p * 2048)()
    needed = ctypes.c_uint32(0)
    if not psapi.EnumProcessModules(handle, mods, ctypes.sizeof(mods), ctypes.byref(needed)):
        return []
    out = []
    for h in mods[: needed.value // ctypes.sizeof(ctypes.c_void_p)]:
        buf = ctypes.create_unicode_buffer(1024)
        if psapi.GetModuleFileNameExW(handle, ctypes.c_void_p(h & 0xFFFF_FFFF_FFFF_FFFF), buf, 1024):
            out.append(buf.value)
    return sorted(out)


def finish(res, outdir, handle, pid):
    p = outdir / "profile.json"
    p.write_text(json.dumps(res, ensure_ascii=False, indent=1), encoding="utf-8")
    print("written:", p)
    print("failures:", res["failures"])
    return 2 if res["failures"] else 0


if __name__ == "__main__":
    sys.exit(main())
