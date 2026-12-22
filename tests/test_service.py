import subprocess

import pytest

from open_niimbot import service
from open_niimbot.cli import main


@pytest.fixture
def systemctl(monkeypatch, tmp_path):
    """Stand in for systemctl, recording calls and failing on request."""
    calls, failing = [], set()

    def fake(*arguments):
        calls.append(arguments)
        failed = arguments[0] in failing
        return subprocess.CompletedProcess(arguments, int(failed), "", "no bus" if failed else "")

    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    monkeypatch.setattr(service, "_systemctl", fake)
    fake.calls, fake.failing = calls, failing
    return fake


def test_install_and_uninstall(systemctl, capsys):
    assert main(["service", "install"]) == 0
    assert "-m open_niimbot serve" in service.unit_path().read_text("utf-8")
    systemctl.calls.clear()
    assert main(["service", "uninstall"]) == 0
    assert systemctl.calls == [("disable", "--now", service.UNIT), ("daemon-reload",)]
    assert not service.is_installed()
    assert "will not start again" in capsys.readouterr().out


def test_uninstall_when_not_installed(systemctl, capsys):
    assert main(["service", "uninstall"]) == 0
    assert systemctl.calls == []
    assert "not installed" in capsys.readouterr().out


def test_failed_uninstall_is_reported_and_can_be_retried(systemctl, capsys):
    main(["service", "install"])
    systemctl.failing.add("disable")
    assert main(["service", "uninstall"]) == 1
    assert "no bus" in capsys.readouterr().err
    assert service.is_installed()
    systemctl.failing.clear()
    assert main(["service", "uninstall"]) == 0
