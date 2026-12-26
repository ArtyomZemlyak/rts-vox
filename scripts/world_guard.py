"""Run one foreground command under a low-priority Windows job.

Examples (from the repository root):
    python -B scripts/world_guard.py --check
    python -B scripts/world_guard.py --probe
    python -B scripts/world_guard.py -- cargo build --profile sim-test -j1 -p render --bin blast

Only processes launched by this invocation are limited. A busy host returns 75.
The wrapper neither retries a command nor changes another process. A CPU cap
does not cap GPU work; use the paused world capture tool with a low FPS limit.
"""
import argparse
import ctypes as C
from ctypes import wintypes as W
from datetime import datetime, timezone
import os
import shutil
import subprocess as sp
import sys
import time

GIB = 1 << 30
BUSY, LOW_MEMORY = 75, 76
WORKERS = ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "RUST_TEST_THREADS",
           "OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS",
           "NUMEXPR_NUM_THREADS", "BLIS_NUM_THREADS", "RTS_VOX_CAPTURE_WORKERS")
BUILD = {"cargo.exe", "rustc.exe", "rustdoc.exe", "cl.exe", "link.exe",
         "lld-link.exe", "msbuild.exe", "blast.exe", "blender.exe"}
PREFIXES = ("blast-", "sim_core-", "render-", "sim-cli", "sim_cli",
            "golden-", "rail-bench", "rail_bench", "bevy-", "rust-lld")
JOB_EXTENDED_LIMITS, JOB_CPU_RATE = 9, 15
KILL_ON_CLOSE, JOB_MEMORY = 0x2000, 0x200
ENABLE, HARD_CAP = 1, 4
DWORD, HANDLE, PTR, SIZE = W.DWORD, W.HANDLE, C.c_void_p, C.c_size_t
U64 = C.c_ulonglong


def log(*args):
    print(datetime.now(timezone.utc).isoformat(timespec="seconds"), *args, file=sys.stderr, flush=True)


def other_work(processes, owner):
    """Exclude the entire job's process tree, even if a child precedes its parent."""
    mine = {owner}
    while True:
        extra = {pid for pid, _, parent in processes if parent in mine} - mine
        if not extra:
            break
        mine.update(extra)
    return any(pid not in mine and
               (name in BUILD or (name.endswith(".exe") and name.startswith(PREFIXES)))
               for pid, name, _ in processes)


def cpu_budget(maximum, busy, other, low_memory):
    """Hundredths of one percent. Nested job limits are relative to their parent."""
    if busy > .88:
        return min(maximum, 75)
    if other or busy > .80 or low_memory:
        return min(maximum, 250)
    if busy > .62:
        return min(maximum, 600)
    return maximum


def usage(before, after):
    idle, elapsed = after[0]-before[0], after[1]-before[1]
    return min(1., max(0., 1. - idle/max(1, elapsed)))


def affinity(mask):
    """Use at most two of the logical processors already allowed to the caller."""
    top = 1 << (mask.bit_length()-1)
    remaining = mask ^ top
    return top | (1 << (remaining.bit_length()-1) if remaining else 0)


def child_env(parent):
    env = dict(parent)
    env.update(dict.fromkeys(WORKERS, "1"))
    env.setdefault("RUST_MIN_STACK", "8388608")
    env["RTS_VOX_CAPTURE_FPS"] = str(min(15, max(1, int(env.get("RTS_VOX_CAPTURE_FPS", 15)))))
    return env


class Basic(C.Structure):
    _fields_ = [("per_process_time", U64), ("job_time", U64), ("flags", DWORD),
                ("min_set", SIZE), ("max_set", SIZE), ("process_count", DWORD),
                ("affinity", SIZE), ("priority", DWORD), ("scheduling", DWORD)]


class Limits(C.Structure):
    _fields_ = [("basic", Basic), ("io", U64*6), ("process_bytes", SIZE),
                ("job_bytes", SIZE), ("peak_process", SIZE), ("peak_job", SIZE)]


class Rate(C.Structure):
    _fields_ = [("flags", DWORD), ("rate", DWORD)]


class Memory(C.Structure):
    _fields_ = [("size", DWORD), ("load", DWORD), ("total", U64),
                ("free", U64), ("extra", U64*5)]


class Process(C.Structure):
    _fields_ = [("size", DWORD), ("uses", DWORD), ("pid", DWORD), ("heap", SIZE),
                ("mod", DWORD), ("threads", DWORD), ("parent", DWORD),
                ("priority", W.LONG), ("flags", DWORD), ("name", W.WCHAR*260)]


def ok(value):
    if not value:
        raise C.WinError(C.get_last_error())
    return value


class Host:
    def __init__(self):
        self.kernel = C.WinDLL("kernel32", use_last_error=True)
        self.current = self.api("GetCurrentProcess", HANDLE)()
        self.times = self.api("GetSystemTimes", W.BOOL, PTR, PTR, PTR)
        self.mem = self.api("GlobalMemoryStatusEx", W.BOOL, PTR)
        self.set = self.api("SetInformationJobObject", W.BOOL, HANDLE, DWORD, PTR, DWORD)
        self.get = self.api("QueryInformationJobObject", W.BOOL, HANDLE, DWORD, PTR, DWORD, PTR)
        self.member = self.api("IsProcessInJob", W.BOOL, HANDLE, HANDLE, PTR)

    def api(self, name, result, *args):
        f = getattr(self.kernel, name)
        f.restype, f.argtypes = result, args
        return f

    def processes(self):
        snapshot = self.api("CreateToolhelp32Snapshot", HANDLE, DWORD, DWORD)(2, 0)
        if snapshot == PTR(-1).value:
            raise C.WinError(C.get_last_error())
        try:
            row = Process()
            row.size = C.sizeof(row)
            advance = self.api("Process32NextW", W.BOOL, HANDLE, PTR)
            ok(self.api("Process32FirstW", W.BOOL, HANDLE, PTR)(snapshot, C.byref(row)))
            rows = []
            while True:
                rows.append((row.pid, row.name.lower(), row.parent))
                if not advance(snapshot, C.byref(row)):
                    if C.get_last_error() != 18:  # ERROR_NO_MORE_FILES
                        raise C.WinError(C.get_last_error())
                    return rows
        finally:
            self.api("CloseHandle", W.BOOL, HANDLE)(snapshot)

    def foreign(self):
        return other_work(self.processes(), os.getpid())

    def clock(self):
        idle, kernel, user = U64(), U64(), U64()
        ok(self.times(C.byref(idle), C.byref(kernel), C.byref(user)))
        return idle.value, kernel.value + user.value

    def memory(self):
        info = Memory()
        info.size = C.sizeof(info)
        ok(self.mem(C.byref(info)))
        return info.total/GIB, info.free/GIB

    def exclusive(self):
        # Both handles stay open for exactly this wrapper process's lifetime.
        # Closing the job while the wrapper itself is in it would kill us.
        create = self.api("CreateMutexW", HANDLE, PTR, W.BOOL, W.LPCWSTR)
        C.set_last_error(0)
        self.lock = ok(create(None, True, "Local\\rtsvox-world-guard"))
        return C.get_last_error() != 183  # ERROR_ALREADY_EXISTS

    def set_rate(self, budget):
        rate = Rate(ENABLE | HARD_CAP, budget)
        ok(self.set(self.job, JOB_CPU_RATE, C.byref(rate), C.sizeof(rate)))
        read = Rate()
        ok(self.get(self.job, JOB_CPU_RATE, C.byref(read), C.sizeof(read), None))
        if (read.flags, read.rate) != (rate.flags, rate.rate):
            raise RuntimeError("CPU rate limit was not installed")

    def require_member(self, process):
        check = W.BOOL()
        ok(self.member(process, self.job, C.byref(check)))
        if not check.value:
            raise RuntimeError("Process is outside the resource-limited job")

    def install(self, budget, memory_limit):
        # Join the job before spawning, so a compiler or linker can never
        # start first and fork unbounded descendants.
        self.job = ok(self.api("CreateJobObjectW", HANDLE, PTR, PTR)(None, None))
        limits = Limits()
        limits.basic.flags = KILL_ON_CLOSE | JOB_MEMORY
        limits.job_bytes = int(memory_limit*GIB)
        ok(self.set(self.job, JOB_EXTENDED_LIMITS, C.byref(limits), C.sizeof(limits)))
        read = self.limits()
        if (read.basic.flags & limits.basic.flags) != limits.basic.flags or read.job_bytes != limits.job_bytes:
            raise RuntimeError("Job memory limit was not installed")
        self.set_rate(budget)
        ok(self.api("SetPriorityClass", W.BOOL, HANDLE, DWORD)(self.current, sp.IDLE_PRIORITY_CLASS))
        mask, system = SIZE(), SIZE()
        ok(self.api("GetProcessAffinityMask", W.BOOL, HANDLE, PTR, PTR)(
            self.current, C.byref(mask), C.byref(system)))
        if mask.value:  # cross-group masks need not fit in a single word
            ok(self.api("SetProcessAffinityMask", W.BOOL, HANDLE, SIZE)(
                self.current, affinity(mask.value)))
        ok(self.api("AssignProcessToJobObject", W.BOOL, HANDLE, HANDLE)(self.job, self.current))
        self.require_member(self.current)

    def limits(self):
        read = Limits()
        ok(self.get(self.job, JOB_EXTENDED_LIMITS, C.byref(read), C.sizeof(read), None))
        return read


def run(host, command, maximum, reserve):
    start = last_change = time.monotonic()
    before = host.clock()
    limit = maximum
    child = sp.Popen(command, env=child_env(os.environ), stdin=sp.DEVNULL,
                     creationflags=sp.IDLE_PRIORITY_CLASS | sp.CREATE_NO_WINDOW)
    if child.poll() is None:
        host.require_member(HANDLE(int(child._handle)))
    while child.poll() is None:
        try:
            child.wait(timeout=6)
        except sp.TimeoutExpired:
            now, after = time.monotonic(), host.clock()
            busy = usage(before, after)
            before = after
            other = host.foreign()
            _, free = host.memory()
            if free < reserve:
                log("Stopping this job for low available RAM:", round(free, 1), "GiB")
                return LOW_MEMORY
            desired = cpu_budget(maximum, busy, other, free < 1.65*reserve)
            if desired < limit or (desired > limit and now-last_change >= 50):
                host.set_rate(desired)
                limit, last_change = desired, now
                log("CPU cap", limit/100, "%; busy", round(100*busy),
                    "%; other build or game", other, "; free GiB", round(free, 1))
    log("exit", child.returncode, "wall_s", round(time.monotonic()-start, 1),
        "peak_job_GiB", round(host.limits().peak_job/GIB, 3))
    return child.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="report current headroom without spawning a child")
    mode.add_argument("--probe", action="store_true", help="verify job setup with a tiny child process")
    parser.add_argument("--cpu", type=int, default=10, help="maximum CPU percentage, 1..100")
    parser.add_argument("--memory", type=int, default=24, help="upper bound on job commit in GiB")
    parser.add_argument("--min-disk", type=int, default=10, help="required free GiB on the working drive")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command
    if command[:1] == ["--"]:
        command = command[1:]
    if bool(command) == bool(args.probe or args.check):
        parser.error("select either --check, --probe or -- COMMAND [ARG...]")
    if not (1 <= args.cpu <= 100 and args.memory >= 1 and args.min_disk >= 0):
        parser.error("invalid CPU, memory or disk budget")
    if os.name != "nt" or C.sizeof(PTR) != 8:
        parser.error("this optional launcher requires 64-bit Python on Windows")
    host = Host()
    if not host.exclusive() or host.foreign():
        log("A build, game or other guarded job is running. Nothing started.")
        return BUSY
    before = host.clock()
    time.sleep(2.5)
    busy = usage(before, host.clock())
    total, free = host.memory()
    disk = shutil.disk_usage(".").free/GIB
    reserve = min(14., max(2., .20*total))
    limit = min(args.memory, int(free-reserve))
    log("busy", round(100*busy, 1), "%; free RAM", round(free, 1), "GiB; free disk", round(disk, 1), "GiB")
    if busy > .45 or free < min(36., .40*total) or disk < args.min_disk or limit < 1 or host.foreign():
        log("Insufficient headroom. Nothing started.")
        return BUSY
    if args.check:
        return 0
    if args.probe:
        command = [sys.executable, "-B", "-c",
                   "import os, ctypes as c; k=c.WinDLL('kernel32'); check=c.c_int(); "
                   "process=c.c_void_p(-1); ok=k.IsProcessInJob(process,None,c.byref(check)); "
                   "priority=k.GetPriorityClass(process); workers=os.environ['CARGO_BUILD_JOBS']; "
                   "print('job',check.value,'priority',priority,'jobs',workers); "
                   "raise SystemExit(0 if ok and check.value and priority==64 and workers=='1' else 1)"]
    host.install(args.cpu*100, limit)
    log("Verified job limits:", args.cpu, "% CPU,", limit, "GiB commit; idle priority")
    if host.foreign():
        log("A different job just started. Nothing started.")
        return BUSY
    return run(host, command, args.cpu*100, reserve)


if __name__ == "__main__":
    sys.exit(main())
