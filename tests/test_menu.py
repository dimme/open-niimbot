import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from open_niimbot import menu
from open_niimbot.cli import main

linux_only = pytest.mark.skipif(sys.platform == "win32", reason="Linux")
windows_only = pytest.mark.skipif(sys.platform != "win32", reason="Windows")


@pytest.fixture
def home(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "share"))
    monkeypatch.setenv("APPDATA", str(tmp_path / "Roaming"))
    return tmp_path


def test_add_and_remove(home, monkeypatch, capsys):
    pytest.importorskip("PySide6")
    monkeypatch.setattr(menu, "_program", lambda: home / "open-niimbot-gui")
    assert main(["menu", "remove"]) == 0
    assert "was not in" in capsys.readouterr().out
    for _ in range(2):  # adding again brings it up to date
        assert main(["menu", "add"]) == 0
        entry = Path(capsys.readouterr().out.removeprefix("Added ").strip())
        assert entry.is_relative_to(home) and entry.stat().st_size
    assert main(["menu", "remove"]) == 0
    assert not entry.exists()
    assert not [path for path in home.rglob("*niimbot*") if path.is_file()]


@linux_only
def test_desktop_entry(home, monkeypatch):
    monkeypatch.setattr(menu, "_program", lambda: Path('/a b/100%/$x"/open-niimbot-gui'))
    entry = menu.add()
    assert 'Exec="/a b/100%%/\\\\$x\\\\"/open-niimbot-gui"\n' in entry.read_text("utf-8")
    assert menu._icon().read_text("utf-8").startswith("<svg")
    if shutil.which("desktop-file-validate"):
        subprocess.run(["desktop-file-validate", str(entry)], check=True)


@windows_only
def test_shortcut_points_to_the_app(home, monkeypatch):
    program = home / "Åsa" / "open-niimbot-gui.exe"
    program.parent.mkdir()
    program.touch()
    monkeypatch.setattr(menu, "_program", lambda: program)
    data = menu.add().read_bytes()
    assert data[:4] == b"L\0\0\0"
    for text in ("open-niimbot-gui.exe", "icon.ico", "Design and print labels"):
        assert text.encode("utf-16-le") in data


def test_program_is_a_full_path(home, monkeypatch):
    name = "open-niimbot-gui.exe" if sys.platform == "win32" else "open-niimbot-gui"
    monkeypatch.setattr(menu.sysconfig, "get_path", lambda *_: str(home))
    monkeypatch.setattr(menu.shutil, "which", lambda _: None)
    with pytest.raises(menu.NiimbotError, match="Install OpenNiimbot again"):
        menu._program()
    (home / name).touch()
    assert menu._program() == home / name
