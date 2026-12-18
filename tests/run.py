#!/usr/bin/env python3
"""appkeeper one-command acceptance: unit -> release build -> integration -> e2e.

Environment: the acceptance container derived from docker/Dockerfile.test
(appkeeper-test:<region>). One container per layer, project namespace
`tests-appkeeper`, target/ masked by a named volume so host artifacts are never
reused. Without docker/podman the same layers run on the host (degraded, noted
in the report).

    python3 tests/run.py                      # all four layers
    python3 tests/run.py --stages unit,build  # subset
    python3 tests/run.py --build-image --region cn

Stdlib only; independent of the test-all skill. Exit code is the verdict.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

TESTS = Path(__file__).resolve().parent
ROOT = TESTS.parent
sys.path.insert(0, str(TESTS / "lib"))
import testall  # noqa: E402  (vendored single-file tool)

PROJECT = "tests-appkeeper"
RUN_ID = datetime.now().strftime("%Y%m%d-%H%M%S")
REPORTS = TESTS / "reports" / RUN_ID
LOGS = REPORTS / "logs"
RUN_DIR = TESTS / ".run"

IMAGE = os.environ.get("AK_TEST_IMAGE", "appkeeper-test:latest")
REGION = os.environ.get("AK_TEST_REGION", "global")
TARGET_VOLUME = f"{PROJECT}-target-{abs(hash(str(ROOT))):x}"[:60]

LAYERS: list[dict] = []
FAILURES: list[dict] = []
EVENTS: list[str] = []
NOTES: list[str] = []

ENGINE: str | None = None
HOST_MODE = False
ACTIVE_CONTAINER: str | None = None
STARTED = time.monotonic()


# ── engine / environment ──────────────────────────────────────────────
def detect_engine() -> str | None:
    for eng in ("docker", "podman"):
        if not shutil.which(eng):
            continue
        try:
            r = subprocess.run([eng, "info"], capture_output=True, timeout=30)
        except (OSError, subprocess.TimeoutExpired):
            continue
        if r.returncode == 0:
            return eng
    return None


def image_present(eng: str) -> bool:
    r = subprocess.run([eng, "image", "inspect", IMAGE], capture_output=True)
    return r.returncode == 0


def build_image(eng: str) -> bool:
    LOGS.mkdir(parents=True, exist_ok=True)
    args = [eng, "build", "-f", str(ROOT / "docker" / "Dockerfile.test"),
            "--build-arg", f"REGION={REGION}", "-t", IMAGE, str(ROOT)]
    print(f"[tests] building {IMAGE} (REGION={REGION}) ...")
    with open(LOGS / "image-build.log", "wb") as f:
        rc = subprocess.run(args, stdout=f, stderr=subprocess.STDOUT).returncode
    if rc != 0:
        FAILURES.append({"layer": "环境", "case": "镜像构建",
                         "detail": f"{IMAGE} 构建失败 (exit {rc})",
                         "evidence": "logs/image-build.log"})
    return rc == 0


# ── command execution ─────────────────────────────────────────────────
def shell(script: str, log_name: str, timeout: int) -> int:
    """Run a layer script; output goes to logs/<name>.log. Returns exit code."""
    global ACTIVE_CONTAINER
    if HOST_MODE:
        trans = script.replace("/work", str(ROOT)).replace("/out", str(REPORTS))
        cmd = ["bash", "-c", trans]
        env = {"PATH": os.environ.get("PATH", ""), "HOME": os.environ.get("HOME", ""),
               "AK_WEBUI_BUILD": "force"}
        cwd = str(ROOT)
    else:
        name = f"{PROJECT}-{RUN_ID}-{log_name}"
        ACTIVE_CONTAINER = name
        cmd = [ENGINE, "run", "--rm", "--name", name,
               "-v", f"{ROOT}:/work",
               "-v", f"{TARGET_VOLUME}:/work/target",
               "-v", f"{REPORTS}:/out",
               "-e", f"HOST_UID={os.getuid()}", "-e", f"HOST_GID={os.getgid()}",
               IMAGE, "bash", "-c", "umask 000; " + script]
        env = None
        cwd = None
    log_path = LOGS / f"{log_name}.log"
    print(f"[tests] layer {log_name} -> {log_path.relative_to(ROOT)}")
    try:
        with open(log_path, "wb") as f:
            rc = subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT,
                                timeout=timeout, env=env, cwd=cwd).returncode
    except subprocess.TimeoutExpired:
        rc = 124
        EVENTS.append(f"层 {log_name} 超时（{timeout}s），已终止")
        if not HOST_MODE and ACTIVE_CONTAINER:
            subprocess.run([ENGINE, "rm", "-f", ACTIVE_CONTAINER], capture_output=True)
    finally:
        ACTIVE_CONTAINER = None
    return rc


def parse_counts(log_name: str) -> tuple[int | None, int | None]:
    """Best-effort test counts from cargo / vitest output."""
    path = LOGS / f"{log_name}.log"
    if not path.exists():
        return None, None
    text = path.read_text(encoding="utf-8", errors="replace")
    # vitest colors its summary; strip SGR sequences before counting.
    text = re.sub(r"\x1b\[[0-9;]*m", "", text)
    total = failed = 0
    found = False
    for m in re.finditer(r"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed", text):
        total += int(m.group(1)) + int(m.group(2))
        failed += int(m.group(2))
        found = True
    for m in re.finditer(r"Tests\s+(\d+) passed", text):
        total += int(m.group(1))
        found = True
    for m in re.finditer(r"Tests\s+(\d+) failed", text):
        failed += int(m.group(1))
        found = True
    return (total, failed) if found else (None, None)


def tail(log_name: str, lines: int = 60) -> str:
    path = LOGS / f"{log_name}.log"
    if not path.exists():
        return ""
    text = path.read_text(encoding="utf-8", errors="replace").rstrip().splitlines()
    return "\n".join(text[-lines:])


def add_layer(name: str, log_name: str, script: str, rc: int, duration: int) -> dict:
    total, failed = parse_counts(log_name)
    entry = {"name": name, "cmd": script.splitlines()[0].strip()[:160],
             "pass": rc == 0, "duration": duration,
             "log": f"logs/{log_name}.log"}
    if total is not None:
        entry["total"] = total
        entry["failed"] = failed or 0
    LAYERS.append(entry)
    return entry


# ── layers ────────────────────────────────────────────────────────────
UNIT = """set -eo pipefail
cd /work
# 24-core parallelism makes the timer-based unit tests (shutdown ordering,
# compose ensure-running) starve each other; 8 threads is measurably stable
# and does not change any assertion.
cargo test --workspace --lib --bins --locked -- --test-threads=8
cd /work/webui
pnpm install --frozen-lockfile --prefer-offline
pnpm exec tsc --noEmit
pnpm test
"""

BUILD = """set -eo pipefail
cd /work/webui
pnpm install --frozen-lockfile --prefer-offline
cd /work
cargo build --release --locked
./target/release/ak --version
"""

INTEGRATION = """set -eo pipefail
cd /work
cargo test -p appkeeper --test foreground_dev --test revamp_integration --locked
"""

E2E = """set -eo pipefail
cd /work
cargo run -p xtask -- e2e
cargo build --quiet --bin ak
cargo run -q -p appkeeper-bench -- --case firehose --duration 10 \
    --daemon /work/target/debug/ak --json /out/bench-firehose.json
"""

LAYER_SPECS = [
    ("单测", "unit", UNIT, 1800),
    ("构建", "build", BUILD, 1800),
    ("集成", "integration", INTEGRATION, 1800),
    ("e2e", "e2e", E2E, 2700),
]


def preflight(script: str) -> bool:
    return shell(script, "preflight", 120) == 0


def chown_back() -> None:
    """Restore host ownership of paths the root container touched."""
    if HOST_MODE or ENGINE is None:
        return
    paths = [ROOT / "webui" / "node_modules", ROOT / "webui" / "dist", REPORTS]
    uid, gid = os.getuid(), os.getgid()
    for p in paths:
        try:
            if p.exists() and p.stat().st_uid != uid and os.geteuid() != 0:
                subprocess.run([ENGINE, "run", "--rm", "-v", f"{p}:/p", IMAGE,
                                "chown", "-R", f"{uid}:{gid}", "/p"],
                               capture_output=True, timeout=120)
        except OSError:
            pass


def on_signal(signum, _frame):
    if not HOST_MODE and ENGINE and ACTIVE_CONTAINER:
        subprocess.run([ENGINE, "rm", "-f", ACTIVE_CONTAINER], capture_output=True)
    print(f"[tests] interrupted by signal {signum}; report not written", file=sys.stderr)
    sys.exit(130)


def main() -> int:
    global ENGINE, HOST_MODE
    ap = argparse.ArgumentParser(description="appkeeper full acceptance runner")
    ap.add_argument("--stages", default="unit,build,integration,e2e",
                    help="comma-separated subset of unit,build,integration,e2e")
    ap.add_argument("--engine", choices=["docker", "podman", "host"], default=None)
    ap.add_argument("--region", default=REGION, choices=["global", "cn"])
    ap.add_argument("--build-image", action="store_true", help="force image rebuild")
    args = ap.parse_args()

    for d in (LOGS, RUN_DIR):
        d.mkdir(parents=True, exist_ok=True)
    for old in RUN_DIR.iterdir():
        if old.is_dir():
            shutil.rmtree(old)
        else:
            old.unlink()

    signal.signal(signal.SIGINT, on_signal)
    signal.signal(signal.SIGTERM, on_signal)

    ENGINE = None if args.engine == "host" else (args.engine or detect_engine())
    HOST_MODE = ENGINE is None
    if HOST_MODE:
        EVENTS.append("未检测到可用的 docker/podman：本机降级执行（未容器化，同构度下降）")
        NOTES.append("装上 docker 后重跑本命令即可恢复容器化验收。")
    else:
        if args.build_image or not image_present(ENGINE):
            if not build_image(ENGINE):
                render()
                return 1
        else:
            EVENTS.append(f"复用已构建镜像 {IMAGE}（未重建；--build-image 强制重建）")

    check = ("set -e; cargo --version; node --version; pnpm --version;"
             " test -x /usr/bin/kill || test -x /bin/kill;"
             ' test -d "$PLAYWRIGHT_BROWSERS_PATH";'
             ' ls "$PLAYWRIGHT_BROWSERS_PATH" | grep -q chromium;'
             " test -w /work; test -w /out")
    if HOST_MODE:
        check = ("set -e; cargo --version; node --version; pnpm --version;"
                 " command -v kill >/dev/null;"
                 f" test -w {ROOT}")
    if not preflight(check):
        FAILURES.append({"layer": "环境", "case": "健康门禁",
                         "detail": "工具链 / 浏览器 / 挂载不可用",
                         "evidence": "logs/preflight.log"})
        for name, log_name, script, _ in LAYER_SPECS:
            if log_name in args.stages.split(","):
                LAYERS.append({"name": name, "cmd": "skipped (环境不健康)",
                               "pass": False, "duration": 0, "log": ""})
        render()
        return 1

    wanted = {s.strip() for s in args.stages.split(",") if s.strip()}
    build_failed = False
    for name, log_name, script, timeout in LAYER_SPECS:
        if log_name not in wanted:
            continue
        if build_failed:
            LAYERS.append({"name": name, "cmd": "skipped (构建失败断路)",
                           "pass": False, "duration": 0, "log": ""})
            FAILURES.append({"layer": name, "case": f"{name} 层",
                             "detail": "构建失败，断路未执行"})
            continue
        t0 = time.monotonic()
        rc = shell(script, log_name, timeout)
        duration = int(time.monotonic() - t0)
        entry = add_layer(name, log_name, script, rc, duration)
        if rc != 0:
            FAILURES.append({"layer": name, "case": f"{name} 层",
                             "detail": f"exit {rc}", "evidence": f"logs/{log_name}.log"})
            NOTES.append(f"失败日志尾部（{log_name}）：\n```\n{tail(log_name)}")
            if log_name == "build":
                build_failed = True
        print(f"[tests] layer {log_name}: {'ok' if rc == 0 else 'FAILED'} ({duration}s)")

    chown_back()
    render()
    return 0 if not FAILURES and all(l["pass"] for l in LAYERS) else 1


def render() -> None:
    markdown, failed = testall.render_report(
        LAYERS, FAILURES, EVENTS, NOTES,
        engine=("host (degraded)" if HOST_MODE else f"{ENGINE} · derived from docker/Dockerfile.test"),
        mode="single container, project tests-appkeeper" if not HOST_MODE else "native processes",
        project=None if HOST_MODE else PROJECT,
        duration_sec=int(time.monotonic() - STARTED),
        sha=None, branch=None,
    )
    out = REPORTS / "report.md"
    out.write_text(markdown, encoding="utf-8")
    print(markdown)
    sha, branch, _dirty = testall.git_baseline()
    (RUN_DIR / "last-run.json").write_text(json.dumps({
        "run_id": RUN_ID,
        "verdict": "不通过" if failed else "通过",
        "sha": sha, "branch": branch,
        "finished": datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
        "report": str(out.relative_to(ROOT)),
    }, ensure_ascii=False, indent=2), encoding="utf-8")


if __name__ == "__main__":
    sys.exit(main())
