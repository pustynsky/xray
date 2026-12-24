"""Measure long-session stability of an Xray MCP stdio server (issue #482).

Windows-only research harness. Each measured cycle edits, creates, renames,
deletes and restores files in a tiny synthetic Rust fixture, then forces a
content and definition reindex. Every cycle returns the fixture to the same
bytes, so growth cannot come from a growing corpus.

The server must run with a private index directory. The harness refuses to
start unless `xray_info.directory` equals `--expect-index-dir`. It never
chooses the cache location itself.
"""

import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import platform
import queue
import statistics
import subprocess
import sys
import threading
import time

BASE_LIB = (
    "//! issue 482 long-session fixture\n"
    "pub fn i482_anchor() -> u32 {\n"
    "    let i482_sentinel_base = 1;\n"
    "    i482_sentinel_base\n"
    "}\n"
    "\n"
    "pub struct I482Holder {\n"
    "    pub value: u32,\n"
    "}\n"
)
BASE_UTIL = "pub fn i482_util(x: u32) -> u32 {\n    x + 1\n}\n"
SCRATCH = "pub fn i482_scratch_fn() -> u32 {\n    let i482_scratch_tok = 7;\n    i482_scratch_tok\n}\n"
EDITS = [("i482_sentinel_base", "i482_sentinel_edit"), ("fn i482_anchor(", "fn i482_anchor_edited(")]

ABSENT = "absent"

# Expected query state after each stage: grep (token -> (files, occurrences)),
# scoped grep (file -> scratch-token files, or "absent" when no workspace file matches) and definitions (name -> file or None).
STATE_BASE = {"grep": {"i482_sentinel_base": (1, 2), "i482_sentinel_edit": (0, 0), "i482_scratch_tok": (0, 0)},
              "file": {"scratch.rs": ABSENT, "moved.rs": ABSENT},
              "defs": {"i482_anchor": "lib.rs", "i482_anchor_edited": None, "i482_scratch_fn": None,
                       "i482_util": "util.rs"}}
STATE_EDIT = {"grep": {"i482_sentinel_base": (0, 0), "i482_sentinel_edit": (1, 2), "i482_scratch_tok": (0, 0)},
              "file": {"scratch.rs": ABSENT, "moved.rs": ABSENT},
              "defs": {"i482_anchor": None, "i482_anchor_edited": "lib.rs", "i482_scratch_fn": None,
                       "i482_util": "util.rs"}}
STATE_CREATE = {"grep": dict(STATE_EDIT["grep"], i482_scratch_tok=(1, 2)), "file": {"scratch.rs": 1, "moved.rs": ABSENT},
                "defs": dict(STATE_EDIT["defs"], i482_scratch_fn="scratch.rs")}
STATE_RENAME = {"grep": STATE_CREATE["grep"], "file": {"scratch.rs": ABSENT, "moved.rs": 1},
                "defs": dict(STATE_EDIT["defs"], i482_scratch_fn="moved.rs")}
STATE_DELETE = STATE_EDIT
# lib.rs: i482_anchor, I482Holder, I482Holder.value; util.rs: i482_util.
BASE_DEFINITIONS = 4
FIXTURE_MESSAGE = "issue 482 fixture"


class PMC(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
            "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage",
            "PrivateUsage")]


class THREADENTRY32(ctypes.Structure):
    _fields_ = [("dwSize", wintypes.DWORD), ("cntUsage", wintypes.DWORD), ("th32ThreadID", wintypes.DWORD),
                ("th32OwnerProcessID", wintypes.DWORD), ("tpBasePri", wintypes.LONG),
                ("tpDeltaPri", wintypes.LONG), ("dwFlags", wintypes.DWORD)]


KERNEL32 = ctypes.WinDLL("kernel32", use_last_error=True) if os.name == "nt" else None


def process_metrics(proc):
    handle = wintypes.HANDLE(int(proc._handle))
    pmc = PMC()
    pmc.cb = ctypes.sizeof(PMC)
    if not KERNEL32.K32GetProcessMemoryInfo(handle, ctypes.byref(pmc), pmc.cb):
        raise ctypes.WinError(ctypes.get_last_error())
    handles = wintypes.DWORD()
    if not KERNEL32.GetProcessHandleCount(handle, ctypes.byref(handles)):
        raise ctypes.WinError(ctypes.get_last_error())
    KERNEL32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    snap = KERNEL32.CreateToolhelp32Snapshot(4, 0)
    threads = 0
    entry = THREADENTRY32()
    entry.dwSize = ctypes.sizeof(THREADENTRY32)
    try:
        ok = KERNEL32.Thread32First(snap, ctypes.byref(entry))
        while ok:
            threads += entry.th32OwnerProcessID == proc.pid
            ok = KERNEL32.Thread32Next(snap, ctypes.byref(entry))
    finally:
        KERNEL32.CloseHandle(snap)
    return {"privateBytes": pmc.PrivateUsage, "workingSet": pmc.WorkingSetSize,
            "peakWorkingSet": pmc.PeakWorkingSetSize, "handles": handles.value, "threads": threads}


def integrity_rid(proc):
    """Return the mandatory integrity RID of a child process (0x1000 is Low)."""
    advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
    advapi32.GetSidSubAuthorityCount.restype = ctypes.POINTER(ctypes.c_ubyte)
    advapi32.GetSidSubAuthority.restype = ctypes.POINTER(wintypes.DWORD)
    token = wintypes.HANDLE()
    if not advapi32.OpenProcessToken(wintypes.HANDLE(int(proc._handle)), 8, ctypes.byref(token)):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        size = wintypes.DWORD()
        advapi32.GetTokenInformation(token, 25, None, 0, ctypes.byref(size))
        buffer = ctypes.create_string_buffer(size.value)
        if not advapi32.GetTokenInformation(token, 25, buffer, size, ctypes.byref(size)):
            raise ctypes.WinError(ctypes.get_last_error())
        sid = ctypes.cast(buffer, ctypes.POINTER(ctypes.c_void_p))[0]
        count = advapi32.GetSidSubAuthorityCount(ctypes.c_void_p(sid))[0]
        return advapi32.GetSidSubAuthority(ctypes.c_void_p(sid), count - 1)[0]
    finally:
        KERNEL32.CloseHandle(token)


def child_env(profile):
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("GIT_")}
    home = str(profile / "home")
    env.update(XRAY_CHECK_UPDATES="0", XRAY_GUIDANCE_PREFIX="0", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=str(profile / "gitconfig-empty"), HOME=home, USERPROFILE=home,
               XDG_CONFIG_HOME=str(profile / "xdg"))
    return env


def make_fixture(root, profile, files=None):
    if root.exists():
        raise RuntimeError(f"fixture already exists: {root}")
    root.mkdir(parents=True)
    for name, text in (files or {"lib.rs": BASE_LIB, "util.rs": BASE_UTIL}).items():
        (root / name).write_bytes(text.encode("ascii"))
    env = child_env(profile)
    git = ["git", "-c", "user.name=i482", "-c", "user.email=i482@example.invalid", "-c", "core.autocrlf=false"]
    for args in (["init", "-q"], ["add", "lib.rs", "util.rs"], ["commit", "-q", "-m", FIXTURE_MESSAGE]):
        subprocess.run(git + args, cwd=root, env=env, check=True)
    head = subprocess.run(git + ["rev-parse", "HEAD"], cwd=root, env=env, check=True, capture_output=True, text=True)
    return head.stdout.strip()


def tree_manifest(root):
    return sorted((p.name, hashlib.sha256(p.read_bytes()).hexdigest()) for p in root.iterdir() if p.is_file())


class Server:
    def __init__(self, args, root, log):
        self.root = root
        cmd = [str(args.binary), "serve", "--standalone", "--dir", str(root), "--ext", "rs", "--watch",
               "--definitions", "--debounce-ms", "100", "--log-level", "warn"]
        if args.rescan_interval_sec is not None:
            cmd += ["--rescan-interval-sec", str(args.rescan_interval_sec)]
        self.stderr = log.open("w", encoding="utf-8")
        self.proc = subprocess.Popen(cmd, cwd=root, env=child_env(args.profile), text=True, encoding="utf-8",
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr)
        self.lines = queue.Queue()
        threading.Thread(target=self._pump, daemon=True).start()
        self.sequence = 0

    def _pump(self):
        for line in self.proc.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def send(self, method, params, timeout, notify=False):
        self.sequence += 1
        request = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            request["id"] = self.sequence
        self.proc.stdin.write(json.dumps(request) + "\n")
        self.proc.stdin.flush()
        if notify:
            return None
        deadline = time.monotonic() + timeout
        while True:
            try:
                line = self.lines.get(timeout=max(0.001, deadline - time.monotonic()))
            except queue.Empty:
                raise TimeoutError(f"{method} got no response in {timeout:.3f}s") from None
            if line is None:
                raise RuntimeError(f"server exited with {self.proc.poll()}")
            response = json.loads(line)
            if response.get("id") == self.sequence:
                if "error" in response:
                    raise RuntimeError(response)
                return response["result"]

    def tool(self, name, arguments, timeout):
        start = time.perf_counter_ns()
        reply = self.send("tools/call", {"name": name, "arguments": arguments}, timeout)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        texts = [item["text"] for item in reply["content"] if item.get("type") == "text"]
        if reply.get("isError"):
            raise RuntimeError(f"{name} failed: {texts}")
        for text in texts:
            if "{" in text:
                return json.loads(text[text.index("{"):]), elapsed
        raise RuntimeError(f"{name} returned no JSON: {texts}")

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=15)
        except (OSError, subprocess.TimeoutExpired):
            self.proc.kill()
            self.proc.wait()
        self.stderr.close()


def definition_files(output, name):
    found = []
    for item in output.get("definitions", []):
        if item.get("name", "").lower() == name.lower():
            found.append(Path(item.get("file", "")).name)
    return sorted(found)


def provisional(tool, out):
    """Describe a result that is not complete and fresh, or return None."""
    status = out.get("resultStatus", {})
    if (status.get("complete") is True and status.get("totalKnown") is True
            and status.get("safeForExhaustiveClaims") is True):
        return None
    return f"{tool}:{status.get('status')}:{','.join(status.get('reasons', []))}"


def scope_absent(out):
    """True when an explicit grep scope matched no workspace file at all (the file is not present)."""
    status = out.get("resultStatus", {})
    coverage = out.get("coverage", {})
    return (status.get("status") == "scope_not_found" and status.get("reasons") == ["scope_not_found"]
            and coverage.get("matchedFiles") == 0 and coverage.get("indexedFiles") == 0
            and coverage.get("unindexedFiles") == 0)


def observe(server, deadline):
    """Run the fixed query set within one deadline; return (observed state, per-query latencies).

    Results that are partial, stale or not exhaustive are listed under "provisional",
    so they can never satisfy an expected state.
    """
    state = {"grep": {}, "file": {}, "defs": {}, "provisional": []}
    latencies = []

    def query(tool, arguments, kind, absent_ok=False):
        out, ms = server.tool(tool, arguments, max(0.001, deadline - time.monotonic()))
        latencies.append((kind, ms))
        if absent_ok and scope_absent(out):
            return None
        reason = provisional(tool, out)
        if reason:
            state["provisional"].append(reason)
        return out

    for token in STATE_BASE["grep"]:
        out = query("xray_grep", {"terms": [token], "substring": False, "countOnly": True}, "grep")
        state["grep"][token] = (out["summary"]["totalFiles"], out["summary"]["totalOccurrences"])
    for name in STATE_BASE["file"]:
        out = query("xray_grep", {"terms": ["i482_scratch_tok"], "substring": False, "countOnly": True,
                                  "file": [name]}, "grepFile", absent_ok=True)
        state["file"][name] = ABSENT if out is None else out["summary"]["totalFiles"]
    for name in STATE_BASE["defs"]:
        out = query("xray_definitions", {"name": [name], "exactNameOnly": True, "maxResults": 10}, "definitions")
        files = definition_files(out, name)
        state["defs"][name] = files[0] if len(files) == 1 else (None if not files else files)
    return state, latencies


def normalize(expected):
    return {"grep": {k: tuple(v) for k, v in expected["grep"].items()}, "file": dict(expected["file"]),
            "defs": dict(expected["defs"]), "provisional": []}


class NotConverged(AssertionError):
    """A failed convergence check, with what was observed after the step limit."""

    def __init__(self, message, diagnosis):
        super().__init__(message)
        self.diagnosis = diagnosis


def without_provisional(state):
    return {key: value for key, value in (state or {}).items() if key != "provisional"}


def diagnose(server, expected, step_limit, began, diagnose_s, last):
    """After a failed step, keep polling to see whether and when the state settles.

    The step has already failed; this only records evidence for the failure record.
    """
    reasons = set(last["provisional"]) if last else set()
    values_at = settled_at = None
    timeouts = 0
    while time.monotonic() - began < diagnose_s:
        try:
            state, _ = observe(server, time.monotonic() + step_limit)
        except TimeoutError:
            timeouts += 1
            continue
        last = state
        reasons.update(state["provisional"])
        if values_at is None and without_provisional(state) == without_provisional(expected):
            values_at = round(time.monotonic() - began, 3)
        if state == expected:
            settled_at = round(time.monotonic() - began, 3)
            break
        time.sleep(0.25)
    return {"stepLimitS": step_limit, "diagnosedForS": round(time.monotonic() - began, 3),
            "valuesMatchedAfterS": values_at, "settledAfterS": settled_at, "queryTimeouts": timeouts,
            "provisionalReasons": sorted(reasons), "lastState": last}


def converge(server, expected, step_limit, diagnose_s=0):
    """Poll the query set until it equals the expected state; return elapsed ms and query latencies.

    With diagnose_s > 0, a failure keeps polling up to diagnose_s seconds from the step start
    before raising, so the failure record shows whether the state settled later.
    """
    start = time.perf_counter()
    began = time.monotonic()
    deadline = began + step_limit
    expected = normalize(expected)
    state = None
    while True:
        try:
            state, latencies = observe(server, deadline)
        except TimeoutError as error:
            message = f"state did not converge in {step_limit}s: {error}; last {state}"
            break
        if state == expected:
            return (time.perf_counter() - start) * 1000, latencies
        if time.monotonic() > deadline:
            message = f"state did not converge in {step_limit}s: expected {expected}, got {state}"
            break
        time.sleep(0.02)
    diagnosis = diagnose(server, expected, step_limit, began, diagnose_s, state) if diagnose_s > 0 else None
    raise NotConverged(message, diagnosis)


def info_summary(info):
    keep = {}
    for index in info.get("indexes", []):
        keep[index.get("type", "?")] = {k: index.get(k) for k in ("files", "definitions", "callSites",
                                                                    "status", "uniqueTokens", "sizeMb")
                                        if k in index}
    return {"indexes": keep, "trigram": info.get("trigram", {}).get("status"),
            "process": info.get("memoryEstimate", {}).get("process"),
            "watcher": info.get("watcher"), "generation": info.get("summary", {}).get("workspaceGeneration")}


def settled(server, step_limit):
    """Wait for two consecutive identical ready summaries one second apart."""
    deadline = time.monotonic() + max(step_limit, 30)
    previous = None
    while True:
        info, _ = server.tool("xray_info", {}, step_limit)
        summary = info_summary(info)
        ready = all("status" not in v for v in summary["indexes"].values())
        stable = {k: v for k, v in summary.items() if k != "process"}
        if ready and previous == stable:
            return summary
        previous = stable if ready else None
        if time.monotonic() > deadline:
            raise AssertionError(f"server did not settle: {summary}")
        time.sleep(1)


class Recorder:
    def __init__(self, path, args):
        self.file = path.open("w", encoding="utf-8")
        self.redactions = []
        for label, value in (("<work>", args.work), ("<index-dir>", args.expect_index_dir),
                             ("<profile>", args.profile), ("<binary>", args.binary),
                             ("<output>", args.output), ("<schedule>", args.idle_schedule)):
            if value is None:
                continue
            value = str(value)
            for form in (value.replace("\\", "\\\\"), value, value.replace("\\", "/")):
                self.redactions.append((form, label))
        # Replace longer paths first so a file next to --work keeps its own label.
        self.redactions.sort(key=lambda pair: len(pair[0]), reverse=True)

    def write(self, record):
        text = json.dumps(record, sort_keys=True)
        for value, label in self.redactions:
            text = text.replace(value, label)
        self.file.write(text + "\n")
        self.file.flush()

    def close(self):
        self.file.close()


def start(args, root, recorder, label):
    started = time.perf_counter()
    server = Server(args, root, args.work / f"{label}.stderr.log")
    server.send("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                               "clientInfo": {"name": "issue482", "version": "1"}}, args.startup_limit)
    server.send("notifications/initialized", {}, 0, notify=True)
    rid = integrity_rid(server.proc)
    if args.require_low_integrity and rid != 0x1000:
        server.close()
        raise SystemExit(f"refusing to measure: server integrity RID is {rid:#x}, not Low")
    info, _ = server.tool("xray_info", {}, args.startup_limit)
    if os.path.normcase(os.path.normpath(info.get("directory", ""))) != os.path.normcase(
            os.path.normpath(str(args.expect_index_dir))):
        server.close()
        raise SystemExit(f"refusing to measure: index directory {info.get('directory')!r} is not the private one")
    summary = settled(server, args.startup_limit)
    definitions = summary["indexes"].get("definition", {}).get("definitions")
    if definitions != BASE_DEFINITIONS:
        server.close()
        raise AssertionError(f"fixture has {definitions} definitions, expected {BASE_DEFINITIONS}")
    converge(server, STATE_BASE, args.startup_limit)
    recorder.write({"kind": "start", "label": label, "startupMs": (time.perf_counter() - started) * 1000,
                    "integrityRid": rid, "info": summary, "metrics": process_metrics(server.proc)})
    return server


def hard_stop(args, metrics):
    if (metrics["privateBytes"] > args.max_private_mib * 2**20 or metrics["handles"] > args.max_handles
            or metrics["threads"] > args.max_threads):
        raise AssertionError(f"hard stop reached: {metrics}")


def run_cycle(server, args, root, cycle, inject_bad):
    stages = {}
    lib = root / "lib.rs"

    def stage(name, action, expected):
        rpc_ms = action()
        if inject_bad:
            expected = dict(expected, grep=dict(expected["grep"], i482_sentinel_base=(9, 9)))
        try:
            converge_ms, latencies = converge(server, expected, args.step_limit,
                                              0 if inject_bad else args.diagnose_s)
        except NotConverged as error:
            if error.diagnosis is not None:
                error.diagnosis.update(stage=name, cycle=cycle)
            raise
        stages[name] = {"rpcMs": rpc_ms, "convergeMs": converge_ms,
                        "queryMs": [ms for _, ms in latencies]}

    def edit(pairs):
        out, ms = server.tool("xray_edit", {"path": str(lib), "edits": [{"search": a, "replace": b,
                                                                          "expectedMatchCount": 1 if "(" in a else 2}
                                                                         for a, b in pairs]}, args.step_limit)
        if out.get("writeStatus") != "committed":
            raise AssertionError(f"edit not committed: {out}")
        return ms

    def create():
        out, ms = server.tool("xray_edit", {"path": str(root / "scratch.rs"), "lineEnding": "lf",
                                            "operations": [{"startLine": 1, "endLine": 0,
                                                            "content": SCRATCH.rstrip("\n")}]}, args.step_limit)
        if out.get("writeStatus") != "committed":
            raise AssertionError(f"create not committed: {out}")
        return ms

    def timed(fn):
        begin = time.perf_counter()
        fn()
        return (time.perf_counter() - begin) * 1000

    stage("edit", lambda: edit(EDITS), STATE_EDIT)
    stage("create", create, STATE_CREATE)
    stage("rename", lambda: timed(lambda: os.replace(root / "scratch.rs", root / "moved.rs")), STATE_RENAME)
    stage("delete", lambda: timed(lambda: os.remove(root / "moved.rs")), STATE_DELETE)
    stage("restore", lambda: edit([(b, a) for a, b in EDITS]), STATE_BASE)
    if tree_manifest(root) != args.baseline:
        raise AssertionError(f"cycle {cycle}: tree differs from baseline: {tree_manifest(root)}")
    def reindex_call(name, accept):
        # A queued watcher batch can win the publication race; docs/concurrency.md
        # documents this error as retryable, so count it instead of failing.
        # totalMs includes failed attempts and backoff.
        begin = time.perf_counter()
        for attempt in range(args.reindex_retries + 1):
            try:
                out, ms = server.tool(name, {}, args.reindex_limit)
            except RuntimeError as error:
                if "changed during rebuild" not in str(error) or attempt == args.reindex_retries:
                    raise
                time.sleep(0.05)
                continue
            if out.get("status") != "ok" or out.get("files") != 2 or not accept(out):
                raise AssertionError(f"{name}: {out}")
            return ms, attempt, (time.perf_counter() - begin) * 1000
        raise AssertionError("unreachable")

    ms, retries, total = reindex_call("xray_reindex", lambda out: out.get("rebuiltFromDisk") is True)
    reindex = {"rpcMs": ms, "retries": retries, "totalMs": total}
    ms, retries, total = reindex_call("xray_reindex_definitions",
                                      lambda out: out.get("definitions") == BASE_DEFINITIONS)
    reindex.update(definitionsRpcMs=ms, definitionsRetries=retries, definitionsTotalMs=total)
    if tree_manifest(root) != args.baseline:
        raise AssertionError(f"cycle {cycle}: tree changed during reindex: {tree_manifest(root)}")
    converge_ms, latencies = converge(server, STATE_BASE, args.step_limit)
    reindex.update(convergeMs=converge_ms, queryMs=[ms for _, ms in latencies])
    stages["reindex"] = reindex
    stages["gitHistory"] = {"rpcMs": git_history(server, args)}
    return stages


def git_history(server, args):
    out, ms = server.tool("xray_git_history", {"repo": str(server.root), "file": "lib.rs"}, args.step_limit)
    commits = [(c.get("hash"), c.get("message")) for c in out.get("commits", [])]
    if commits != [(args.fixture_head, FIXTURE_MESSAGE)]:
        raise AssertionError(f"git history does not show only the fixture commit: {commits}")
    return ms


def run_idle(server, args):
    stages = {}
    for name in ("edit", "create", "rename", "delete", "restore", "reindex"):
        converge_ms, latencies = converge(server, STATE_BASE, args.step_limit)
        stages[name] = {"convergeMs": converge_ms, "queryMs": [ms for _, ms in latencies]}
    stages["gitHistory"] = {"rpcMs": git_history(server, args)}
    return stages


def load_schedule(path, total):
    """Map cycle number to elapsed seconds from a completed cycle-arm record."""
    schedule = {r["cycle"]: r["elapsedS"] for r in load(path) if r["kind"] == "cycle"}
    if sorted(schedule) != list(range(1, total + 1)):
        raise SystemExit(f"--idle-schedule must cover cycles 1..{total}")
    return schedule


def sample(server, args, recorder, label, cycle, began):
    summary = settled(server, args.step_limit)
    metrics = process_metrics(server.proc)
    hard_stop(args, metrics)
    recorder.write({"kind": "sample", "label": label, "cycle": cycle, "elapsedS": time.monotonic() - began,
                    "metrics": metrics, "info": summary})


def final_queries(server, args):
    state, _ = observe(server, time.monotonic() + args.step_limit)
    out, _ = server.tool("xray_definitions", {"file": ["lib.rs", "util.rs"], "maxResults": 100}, args.step_limit)
    reason = provisional("xray_definitions", out)
    if reason or state["provisional"]:
        raise AssertionError(f"final queries are provisional: {reason} {state['provisional']}")
    defs = sorted((d.get("name"), d.get("kind"), Path(d.get("file", "")).name, d.get("lines"))
                  for d in out.get("definitions", []))
    return {"state": normalize(state), "definitions": defs}


def write_meta(args, recorder):
    recorder.write({"kind": "meta", "mode": args.mode, "binarySha256": hashlib.sha256(args.binary.read_bytes())
                    .hexdigest(), "harnessSha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                    "python": platform.python_version(), "os": platform.platform(),
                    "cpus": os.cpu_count(), "args": {k: str(v) for k, v in vars(args).items()
                                                     if k not in ("baseline", "fixture_head")}})


def measure(args):
    args.work.mkdir(parents=True, exist_ok=True)
    recorder = Recorder(args.output, args)
    root = args.work / f"i482fx-{args.mode}"
    args.fixture_head = make_fixture(root, args.profile)
    args.baseline = tree_manifest(root)
    total = args.smoke + args.warmup + args.cycles
    schedule = load_schedule(args.idle_schedule, total) if args.mode == "idle" else None
    write_meta(args, recorder)
    server = start(args, root, recorder, args.mode)
    began = time.monotonic()
    try:
        for cycle in range(1, total + 1):
            if time.monotonic() - began > args.time_cap_min * 60:
                recorder.write({"kind": "stopped", "reason": "time cap", "cycle": cycle})
                raise AssertionError(f"time cap reached before cycle {cycle}")
            phase = "smoke" if cycle <= args.smoke else "warmup" if cycle <= args.smoke + args.warmup else "measured"
            if schedule:
                stages = run_idle(server, args)
                time.sleep(max(0.0, schedule[cycle] - (time.monotonic() - began)))
            else:
                stages = run_cycle(server, args, root, cycle, args.inject_bad_expectation and cycle == 1)
            metrics = process_metrics(server.proc)
            hard_stop(args, metrics)
            recorder.write({"kind": "cycle", "cycle": cycle, "phase": phase, "stages": stages,
                            "elapsedS": time.monotonic() - began, "privateBytes": metrics["privateBytes"]})
            if cycle == args.smoke + args.warmup or (cycle > args.smoke + args.warmup and
                                                     (cycle - args.smoke - args.warmup) % args.sample_every == 0):
                sample(server, args, recorder, "measured", cycle, began)
        for tick in range(int(args.cooldown_s // 30)):
            time.sleep(30)
            sample(server, args, recorder, "cooldown", tick + 1, began)
        recorder.write({"kind": "final", "queries": final_queries(server, args), "manifest": tree_manifest(root)})
    except Exception as error:
        recorder.write({"kind": "failure", "error": repr(error), "diagnosis": getattr(error, "diagnosis", None)})
        raise
    finally:
        server.close()
        recorder.close()


def fresh(args):
    args.work.mkdir(parents=True, exist_ok=True)
    recorder = Recorder(args.output, args)
    write_meta(args, recorder)
    try:
        for launch in range(1, args.fresh_launches + 1):
            root = args.work / f"i482fx-fresh{launch}"
            args.fixture_head = make_fixture(root, args.profile)
            server = start(args, root, recorder, f"fresh{launch}")
            try:
                for tick in range(args.fresh_probes):
                    converge(server, STATE_BASE, args.step_limit)
                    sample(server, args, recorder, f"fresh{launch}", tick, time.monotonic())
                recorder.write({"kind": "final", "launch": launch, "queries": final_queries(server, args)})
            finally:
                server.close()
    except Exception as error:
        recorder.write({"kind": "failure", "error": repr(error), "diagnosis": getattr(error, "diagnosis", None)})
        raise
    finally:
        recorder.close()


def load(path):
    return [json.loads(line) for line in Path(path).read_text(encoding="utf-8").splitlines()]


def percentile(values, p):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, max(0, round(p / 100 * len(ordered) + 0.5) - 1))]


class IncompleteRun(Exception):
    pass


# The idle control must span the cycle arm's measured window within this fraction.
WINDOW_TOLERANCE = 0.05


def require_complete(name, records, mode):
    """Reject a record set unless it is one finished run with every planned cycle and sample."""
    metas = [r for r in records if r["kind"] == "meta"]
    if len(metas) != 1 or metas[0].get("mode") != mode:
        raise IncompleteRun(f"{name}: expected exactly one {mode} meta record")
    options = metas[0]["args"]
    if options.get("inject_bad_expectation") != "False":
        raise IncompleteRun(f"{name}: self-test runs cannot be analyzed")
    if options.get("rescan_interval_sec") not in (None, "None"):
        raise IncompleteRun(f"{name}: diagnostic runs with a non-default rescan interval cannot be analyzed")
    bad = [r for r in records if r["kind"] in ("failure", "stopped")]
    if bad:
        raise IncompleteRun(f"{name}: run did not finish: {bad[0]}")
    finals = [r for r in records if r["kind"] == "final"]
    if mode == "fresh":
        launches = int(options["fresh_launches"])
        if launches < 1 or [r.get("launch") for r in finals] != list(range(1, launches + 1)):
            raise IncompleteRun(f"{name}: expected final records for launches 1..{launches}")
        return metas[0]
    if mode == "idle" and options.get("idle_schedule") in (None, "None"):
        raise IncompleteRun(f"{name}: idle run was not paced by a cycle-arm schedule")
    smoke, warmup, cycles, every = (int(options[k]) for k in ("smoke", "warmup", "cycles", "sample_every"))
    if cycles < 500 or every < 1:
        raise IncompleteRun(f"{name}: need at least 500 measured cycles to compare first and last 250")
    numbers = [r["cycle"] for r in records if r["kind"] == "cycle"]
    if numbers != list(range(1, smoke + warmup + cycles + 1)):
        raise IncompleteRun(f"{name}: cycle records are not 1..{smoke + warmup + cycles}")
    sampled = [r["cycle"] for r in records if r["kind"] == "sample" and r["label"] == "measured"]
    if sampled != [smoke + warmup + k * every for k in range(cycles // every + 1)]:
        raise IncompleteRun(f"{name}: measured samples are missing or out of order")
    cooldown = [r for r in records if r["kind"] == "sample" and r["label"] == "cooldown"]
    if len(cooldown) != int(float(options["cooldown_s"]) // 30):
        raise IncompleteRun(f"{name}: cooldown samples are missing")
    if len(finals) != 1:
        raise IncompleteRun(f"{name}: expected one final record")
    return metas[0]


def measured_window(records):
    samples = [r for r in records if r["kind"] == "sample" and r["label"] == "measured"]
    return samples[-1]["elapsedS"] - samples[0]["elapsedS"]


def analyze_records(cycle, idle, fresh_runs):
    metas = [require_complete("cycle", cycle, "cycle"), require_complete("idle", idle, "idle"),
             require_complete("fresh", fresh_runs, "fresh")]
    if len({m["binarySha256"] for m in metas}) != 1:
        raise IncompleteRun("cycle, idle and fresh runs used different binaries")
    windows = {"cycle": measured_window(cycle), "idle": measured_window(idle)}
    if abs(windows["idle"] - windows["cycle"]) > WINDOW_TOLERANCE * windows["cycle"]:
        raise IncompleteRun(f"idle measured window does not match the cycle arm: {windows}")
    report = {"binarySha256": metas[0]["binarySha256"], "measuredWindowS": windows}
    for name, records in (("cycle", cycle), ("idle", idle)):
        samples = [r for r in records if r["kind"] == "sample" and r["label"] == "measured"]
        first, last = samples[:3], samples[-3:]
        drift = {}
        for metric in ("privateBytes", "workingSet", "handles", "threads"):
            drift[metric] = (statistics.median(s["metrics"][metric] for s in last)
                             - statistics.median(s["metrics"][metric] for s in first))
        cycles = [r for r in records if r["kind"] == "cycle" and r["phase"] == "measured"]
        latency = {}
        for stage in cycles[0]["stages"]:
            def series(rows, key):
                return [row["stages"][stage][key] for row in rows if key in row["stages"][stage]]
            for key in ("rpcMs", "convergeMs", "totalMs", "definitionsTotalMs"):
                head, tail = series(cycles[:250], key), series(cycles[-250:], key)
                if head and tail:
                    latency[f"{stage}.{key}"] = {"p50First": percentile(head, 50), "p95First": percentile(head, 95),
                                                 "p50Last": percentile(tail, 50), "p95Last": percentile(tail, 95)}
        retries = [row["stages"].get("reindex", {}) for row in cycles]
        report[name] = {"samples": len(samples), "cycles": len(cycles), "drift": drift,
                        "reindexRetries": {
                            "content": sum(r.get("retries", 0) for r in retries),
                            "definitions": sum(r.get("definitionsRetries", 0) for r in retries),
                            "first250": sum(r.get("retries", 0) + r.get("definitionsRetries", 0)
                                            for r in retries[:250]),
                            "last250": sum(r.get("retries", 0) + r.get("definitionsRetries", 0)
                                           for r in retries[-250:])},
                        "firstMetrics": first[0]["metrics"], "lastMetrics": last[-1]["metrics"],
                        "latency": latency}
    base = report["cycle"]["firstMetrics"]["privateBytes"]
    adjusted = {m: report["cycle"]["drift"][m] - report["idle"]["drift"][m] for m in report["cycle"]["drift"]}
    flags = {
        "privateBytes": adjusted["privateBytes"] > max(16 * 2**20, 0.2 * base),
        "handles": adjusted["handles"] > 8,
        "threads": adjusted["threads"] > 2,
        "latency": sorted(k for k, v in report["cycle"]["latency"].items()
                          if v["p95Last"] > 1.5 * v["p95First"] and v["p95Last"] - v["p95First"] > 100),
    }
    cycle_final = next(r for r in cycle if r["kind"] == "final")["queries"]
    fresh_finals = [r["queries"] for r in fresh_runs if r["kind"] == "final"]
    report["idleAdjustedDrift"] = adjusted
    report["flags"] = flags
    report["freshMatches"] = [q == cycle_final for q in fresh_finals]
    report["freshStartMetrics"] = [r["metrics"] for r in fresh_runs if r["kind"] == "start"]
    report["cooldown"] = [r["metrics"] for r in cycle if r["kind"] == "sample" and r["label"] == "cooldown"]
    return report


def analyze(args):
    try:
        report = analyze_records(*(load(path) for path in args.analyze))
    except IncompleteRun as error:
        raise SystemExit(f"refusing to analyze: {error}") from None
    print(json.dumps(report, indent=2, sort_keys=True))


def analyzer_selftest(args):
    """Check that the analyzer accepts the given complete runs and rejects incomplete variants."""
    cycle, idle, fresh_runs = (load(path) for path in args.analyzer_selftest)
    analyze_records(cycle, idle, fresh_runs)

    def without_last(records, predicate):
        index = max(i for i, r in enumerate(records) if predicate(r))
        return records[:index] + records[index + 1:]

    def with_meta(records, **changes):
        return [dict(r, **changes) if r["kind"] == "meta" else r for r in records]

    def with_option(records, **changes):
        return [dict(r, args=dict(r["args"], **changes)) if r["kind"] == "meta" else r for r in records]

    def stretched(records):
        return [dict(r, elapsedS=r["elapsedS"] * 1.2) if r["kind"] == "sample" else r for r in records]

    mutations = {
        "last measured cycle missing": (without_last(cycle, lambda r: r["kind"] == "cycle"), idle, fresh_runs),
        "time cap stop record": (cycle + [{"kind": "stopped", "reason": "time cap"}], idle, fresh_runs),
        "idle failure record": (cycle, idle + [{"kind": "failure", "error": "x"}], fresh_runs),
        "cycle final missing": (without_last(cycle, lambda r: r["kind"] == "final"), idle, fresh_runs),
        "cooldown sample missing": (without_last(cycle, lambda r: r.get("label") == "cooldown"), idle, fresh_runs),
        "measured sample missing": (cycle, without_last(idle, lambda r: r.get("label") == "measured"), fresh_runs),
        "fresh launch missing": (cycle, idle, without_last(fresh_runs, lambda r: r["kind"] == "final")),
        "fresh meta missing": (cycle, idle, [r for r in fresh_runs if r["kind"] != "meta"]),
        "idle window not matched": (cycle, stretched(idle), fresh_runs),
        "idle without schedule": (cycle, with_option(idle, idle_schedule="None"), fresh_runs),
        "different binary": (cycle, with_meta(idle, binarySha256="0" * 64), fresh_runs),
        "self-test input": (with_option(cycle, inject_bad_expectation="True"), idle, fresh_runs),
        "diagnostic rescan interval": (cycle, with_option(idle, rescan_interval_sec="30"), fresh_runs),
    }
    accepted = []
    for label, inputs in mutations.items():
        try:
            analyze_records(*inputs)
            accepted.append(label)
        except IncompleteRun:
            pass
    print(json.dumps({"complete": "accepted", "rejectedMutations": len(mutations) - len(accepted),
                      "acceptedMutations": accepted}, indent=2))
    return 1 if accepted else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--expect-index-dir", type=Path)
    parser.add_argument("--work", type=Path, help="new private directory for fixtures and logs")
    parser.add_argument("--profile", type=Path, help="private HOME/XDG directory with gitconfig-empty")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--mode", choices=("cycle", "idle", "fresh"), default="cycle")
    parser.add_argument("--smoke", type=int, default=10)
    parser.add_argument("--warmup", type=int, default=30)
    parser.add_argument("--cycles", type=int, default=1000)
    parser.add_argument("--sample-every", type=int, default=25)
    parser.add_argument("--cooldown-s", type=float, default=300)
    parser.add_argument("--idle-schedule", type=Path,
                        help="idle mode: completed cycle-arm JSONL whose per-cycle elapsed times pace this run")
    parser.add_argument("--fresh-launches", type=int, default=3)
    parser.add_argument("--fresh-probes", type=int, default=3)
    parser.add_argument("--step-limit", type=float, default=5)
    parser.add_argument("--reindex-limit", type=float, default=30)
    parser.add_argument("--rescan-interval-sec", type=int,
                        help="diagnostic only: pass this periodic rescan interval to the server "
                             "(default: server default); such runs cannot be analyzed")
    parser.add_argument("--diagnose-s", type=float, default=330,
                        help="after a failed cycle step, keep polling this long from the step start and record "
                             "whether the state settled; the step still fails (0 disables)")
    parser.add_argument("--startup-limit", type=float, default=60)
    parser.add_argument("--time-cap-min", type=float, default=90)
    parser.add_argument("--max-private-mib", type=int, default=512)
    parser.add_argument("--max-handles", type=int, default=1024)
    parser.add_argument("--max-threads", type=int, default=128)
    parser.add_argument("--reindex-retries", type=int, default=3)
    parser.add_argument("--require-low-integrity", action="store_true",
                        help="refuse unless the server runs at Low integrity (binary labeled Low)")
    parser.add_argument("--inject-bad-expectation", action="store_true", help="self-test: cycle 1 must fail")
    parser.add_argument("--analyze", nargs=3, metavar=("CYCLE", "IDLE", "FRESH"))
    parser.add_argument("--analyzer-selftest", nargs=3, metavar=("CYCLE", "IDLE", "FRESH"),
                        help="accept these complete runs and reject incomplete variants of them")
    args = parser.parse_args()
    if args.analyze:
        return analyze(args)
    if args.analyzer_selftest:
        return analyzer_selftest(args)
    if os.name != "nt":
        raise SystemExit("this harness samples Windows process counters")
    for name in ("binary", "expect_index_dir", "work", "profile", "output"):
        if getattr(args, name) is None:
            parser.error(f"--{name.replace('_', '-')} is required")
    if (args.mode == "idle") != (args.idle_schedule is not None):
        parser.error("--idle-schedule is required in idle mode and only valid there")
    if args.work.exists():
        raise SystemExit(f"--work must be a new directory: {args.work}")
    (fresh if args.mode == "fresh" else measure)(args)


if __name__ == "__main__":
    sys.exit(main())
