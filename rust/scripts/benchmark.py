import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import hashlib
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time

from desktop_check import (
    Fixture, KERNEL, PSAPI, USER, bounds, find_main, send_message, launch, press, signature, stop, visible, wait_for,
)

MIB = 1024**2
DPI_SCALE = USER.GetDpiForSystem() / 96


class ProcessEntry(C.Structure):
    _fields_ = [
        ("size", W.DWORD), ("usage", W.DWORD), ("pid", W.DWORD),
        ("heap", C.c_size_t), ("module", W.DWORD), ("threads", W.DWORD),
        ("parent", W.DWORD), ("priority", W.LONG), ("flags", W.DWORD),
        ("exe", W.WCHAR * 260),
    ]


class MemoryCounters(C.Structure):
    _fields_ = [
        ("size", W.DWORD), ("faults", W.DWORD),
        ("peak_working", C.c_size_t), ("working", C.c_size_t),
        ("peak_paged", C.c_size_t), ("paged", C.c_size_t),
        ("peak_unpaged", C.c_size_t), ("unpaged", C.c_size_t),
        ("pagefile", C.c_size_t), ("peak_pagefile", C.c_size_t),
        ("private", C.c_size_t),
    ]


snapshot = signature(KERNEL, "CreateToolhelp32Snapshot", W.HANDLE, W.DWORD, W.DWORD)
first = signature(KERNEL, "Process32FirstW", W.BOOL, W.HANDLE, C.POINTER(ProcessEntry))
advance = signature(KERNEL, "Process32NextW", W.BOOL, W.HANDLE, C.POINTER(ProcessEntry))
open_process = signature(KERNEL, "OpenProcess", W.HANDLE, W.DWORD, W.BOOL, W.DWORD)
close_handle = signature(KERNEL, "CloseHandle", W.BOOL, W.HANDLE)
get_memory = signature(PSAPI, "GetProcessMemoryInfo", W.BOOL, W.HANDLE, C.POINTER(MemoryCounters), W.DWORD)


def children(root):
    handle = snapshot(2, 0)
    if handle == C.c_void_p(-1).value:
        raise C.WinError(C.get_last_error())
    by_parent = {}
    item = ProcessEntry(size=C.sizeof(ProcessEntry))
    try:
        found = first(handle, C.byref(item))
        while found:
            by_parent.setdefault(item.parent, []).append((item.pid, item.exe.lower()))
            found = advance(handle, C.byref(item))
    finally:
        close_handle(handle)
    owned, pending = {}, [root]
    while pending:
        for pid, name in by_parent.get(pending.pop(), []):
            if pid not in owned and pid != root:
                owned[pid] = name
                pending.append(pid)
    return {pid for pid, name in owned.items() if name == "msedgewebview2.exe"}


def memory(pid):
    handle = open_process(0x1000, False, pid)
    if not handle:
        return None
    try:
        item = MemoryCounters(size=C.sizeof(MemoryCounters))
        if get_memory(handle, C.byref(item), item.size):
            return item.private, item.working
        return None
    finally:
        close_handle(handle)


def sample(root):
    host = memory(root)
    assert host, f"cannot read memory for process {root}"
    members = [m for pid in children(root) if (m := memory(pid))]
    assert members, f"no WebView2 descendants for {root}"
    return {
        "host_private_mib": host[0] / MIB,
        "tree_private_mib": (host[0] + sum(m[0] for m in members)) / MIB,
        "tree_working_mib": (host[1] + sum(m[1] for m in members)) / MIB,
        "webview_processes": len(members),
    }


def stable_memory(pid, start_delay):
    time.sleep(start_delay)
    reads = []
    for _ in range(3):
        reads.append(sample(pid))
        time.sleep(0.33)
    return {k: round(statistics.median(item[k] for item in reads), 3) for k in reads[0]}


def trial(variant, exe, number, run_dir, fixture, tab_count):
    rust = variant in ("rust", "rust_baseline")
    page = f"{variant.replace('_', '-')}-{number}"
    profile = run_dir / "profiles" / page
    started = time.perf_counter()
    size = "900x650" if rust else f"{round(900 / DPI_SCALE)}x{round(650 / DPI_SCALE)}"
    extras = [f"{page}-t{n}" for n in range(2, tab_count + 1)]
    proc = launch(exe, profile, fixture.url + "/" + page, size=size,
                  tabs=[f"{fixture.url}/{name}" for name in extras],
                  switches=("--instance-hotkey", "Ctrl+Alt+Shift+F9"))
    seen_pids = set()
    try:
        native_class = "TrayChromeRustPrototype" if rust else None
        hwnd = wait_for(lambda: find_main(proc.pid, native_class), f"{page} window")
        window_ready = time.perf_counter()
        ready = wait_for(lambda: fixture.seen("ready", page), f"{page} ready", timeout=25)
        loads = [wait_for(lambda: fixture.seen("loaded", name), f"{name} loaded", timeout=25)
                 for name in extras]
        shown = stable_memory(proc.pid, 2)
        left, top, right, bottom = bounds(hwnd)
        seen_pids |= children(proc.pid)
        if rust:
            # Send the native command selected by the boss hotkey.
            send_message(hwnd, 0x8002, 2, 0)
        else:
            press(0x11, 0x12, 0x10, 0x78)
        wait_for(lambda: not visible(hwnd), f"{page} hidden")
        hidden = stable_memory(proc.pid, 2)
        seen_pids |= children(proc.pid)
        row = {
            "variant": variant,
            "round": number,
            "tabs": tab_count,
            "exe_bytes": exe.stat().st_size,
            "window_ms": round((window_ready - started) * 1000, 1),
            "page_ready_ms": round((ready - started) * 1000, 1),
            "all_tabs_loaded_ms": round((max([ready] + loads) - started) * 1000, 1),
            "window_width_px": right - left,
            "window_height_px": bottom - top,
            **{f"shown_{k}": v for k, v in shown.items()},
            **{f"hidden_{k}": v for k, v in hidden.items()},
        }
        print(json.dumps(row), flush=True)
        return row
    finally:
        stop(proc)
        # Wait on the previous run's children only, to avoid overlap with the next sample.
        deadline = time.perf_counter() + 8
        while any(memory(pid) for pid in seen_pids) and time.perf_counter() < deadline:
            time.sleep(0.15)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--rust-baseline", type=Path)
    parser.add_argument("--cs-framework", type=Path)
    parser.add_argument("--cs-self-contained", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--tabs", type=int, choices=(1, 3), default=1)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("rounds must be positive")
    variants = {"rust": args.rust.resolve()}
    if args.rust_baseline and not (args.cs_framework or args.cs_self_contained):
        variants["rust_baseline"] = args.rust_baseline.resolve()
    elif not args.rust_baseline and args.cs_framework and args.cs_self_contained:
        variants.update(cs_framework=args.cs_framework.resolve(), cs_self_contained=args.cs_self_contained.resolve())
    else:
        parser.error("supply --rust-baseline or both C# executables")
    for path in variants.values():
        if not path.is_file():
            parser.error(f"missing executable: {path}")
    args.output.mkdir(parents=True, exist_ok=True)
    hashes = {}
    for label, path in variants.items():
        with path.open("rb") as executable:
            hashes[label] = hashlib.file_digest(executable, "sha256").hexdigest()
    profiles = tempfile.TemporaryDirectory(prefix="traychrome-bench-", ignore_cleanup_errors=True)
    run_dir = Path(profiles.name)
    fixture = Fixture()
    rows = []
    try:
        with (args.output / "runs.csv").open("w", newline="", encoding="utf-8") as csv_file:
            writer = None
            ordered = list(variants)
            for round_number in range(args.rounds):
                offset = round_number % len(variants)
                for label in ordered[offset:] + ordered[:offset]:
                    row = trial(label, variants[label], round_number + 1, run_dir, fixture, args.tabs)
                    rows.append(row)
                    if writer is None:
                        writer = csv.DictWriter(csv_file, fieldnames=row)
                        writer.writeheader()
                    writer.writerow(row)
                    csv_file.flush()
    finally:
        fixture.close()
        profiles.cleanup()

    summary = {
        "os": platform.platform(),
        "rounds_per_variant": args.rounds,
        "tabs": args.tabs,
        "exe_sha256": hashes,
        "variant_medians": {},
    }
    for label in variants:
        group = [row for row in rows if row["variant"] == label]
        summary["variant_medians"][label] = {
            key: round(statistics.median(row[key] for row in group), 2)
            for key in group[0] if key not in {"variant", "round", "tabs"}
        }
    (args.output / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary, indent=2), flush=True)


if __name__ == "__main__":
    main()
