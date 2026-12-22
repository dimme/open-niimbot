"""Runs the web agent in the background with a systemd user service."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

from .errors import NiimbotError

UNIT = "open-niimbot.service"


def unit_path() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config"
    return Path(base) / "systemd/user" / UNIT


def unit_text() -> str:
    python = sys.executable.replace("%", "%%").replace('"', '\\"')
    return f"""[Unit]
Description=OpenNiimbot web agent

[Service]
ExecStart="{python}" -m open_niimbot serve
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
"""


def _systemctl(*arguments: str) -> subprocess.CompletedProcess:
    if not shutil.which("systemctl"):
        raise NiimbotError(
            "Background start needs systemd. Add 'open-niimbot serve' to your startup programs."
        )
    return subprocess.run(["systemctl", "--user", *arguments], capture_output=True, text=True)


def _run(*arguments: str) -> None:
    result = _systemctl(*arguments)
    if result.returncode:
        raise NiimbotError(f"systemctl {arguments[0]} failed: {result.stderr.strip()}")


def install() -> None:
    _systemctl("--version")
    path = unit_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(unit_text(), "utf-8")
    _run("daemon-reload")
    _run("enable", UNIT)
    _run("restart", UNIT)


def uninstall() -> bool:
    """Stop and remove the service. Returns False if it was not installed."""
    if not is_installed():
        return False
    # If this fails the unit file stays, so that uninstalling can be retried.
    _run("disable", "--now", UNIT)
    unit_path().unlink(missing_ok=True)
    _run("daemon-reload")
    return True


def is_installed() -> bool:
    return unit_path().exists()
