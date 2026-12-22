"""Puts the app in the applications menu, for the current user.

On Linux that is a desktop entry and an icon in the places that all desktops
look in. On Windows it is a shortcut in the Start menu.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import sysconfig
from pathlib import Path

from .errors import NiimbotError

ICONS = Path(__file__).parent / "gui"


def add() -> Path:
    """Add the menu entry, or bring an existing one up to date."""
    program = _program()
    entry = _entry()
    entry.parent.mkdir(parents=True, exist_ok=True)
    if sys.platform == "win32":
        _create_shortcut(entry, program, ICONS / "icon.ico")
    else:
        _icon().parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ICONS / "icon.svg", _icon())
        entry.write_text(_desktop_entry(program), "utf-8")
        _refresh()
    return entry


def remove() -> bool:
    """Remove the menu entry. Returns False if there was none."""
    entry = _entry()
    found = entry.exists()
    entry.unlink(missing_ok=True)
    if sys.platform != "win32":
        _icon().unlink(missing_ok=True)
        _refresh()
    return found


def _entry() -> Path:
    if sys.platform == "win32":
        base = os.environ.get("APPDATA") or Path.home() / "AppData/Roaming"
        return Path(base) / "Microsoft/Windows/Start Menu/Programs/OpenNiimbot.lnk"
    if sys.platform == "darwin":
        raise NiimbotError("Menu entries are made on Linux and Windows only.")
    return _data_dir() / "applications/open-niimbot.desktop"


def _program() -> Path:
    """Find the command that starts the app without a terminal."""
    name = "open-niimbot-gui.exe" if sys.platform == "win32" else "open-niimbot-gui"
    # A full path, since menus do not always know about ~/.local/bin.
    for scheme in (sysconfig.get_default_scheme(), sysconfig.get_preferred_scheme("user")):
        path = Path(sysconfig.get_path("scripts", scheme)) / name
        if path.exists():
            return path
    found = shutil.which(name)
    if not found:
        raise NiimbotError(f"Could not find {name}. Install OpenNiimbot again, see README.md.")
    return Path(found).absolute()


# Linux


def _data_dir() -> Path:
    return Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")


def _icon() -> Path:
    return _data_dir() / "icons/hicolor/scalable/apps/open-niimbot.svg"


def _desktop_entry(program: Path) -> str:
    # Quoted as the desktop entry specification asks for.
    command = str(program)
    for character in '\\"`$':
        command = command.replace(character, "\\" + character)
    command = command.replace("\\", "\\\\").replace("%", "%%")
    return f"""[Desktop Entry]
Type=Application
Name=OpenNiimbot
GenericName=Label designer
Comment=Design and print labels
Exec="{command}"
Icon=open-niimbot
Terminal=false
Categories=Office;
Keywords=label;niimbot;barcode;qr;printer;
StartupWMClass=open-niimbot-gui
"""


def _refresh() -> None:
    """Tell desktops that keep an index. Most notice changes by themselves."""
    icons = _data_dir() / "icons/hicolor"
    commands = [["update-desktop-database", "-q", str(_data_dir() / "applications")]]
    # Only if there is one: a new index would hide icons that are added without it.
    if (icons / "icon-theme.cache").exists():
        commands.append(["gtk-update-icon-cache", "-q", "-t", "-f", str(icons)])
    for command in commands:
        if shutil.which(command[0]):
            subprocess.run(command, capture_output=True)


# Windows


def _create_shortcut(shortcut: Path, program: Path, icon: Path) -> None:
    """Write a .lnk file with the Windows shell, through its COM interfaces."""
    import ctypes
    import uuid
    from ctypes import wintypes

    def guid(text: str):
        return (ctypes.c_byte * 16).from_buffer_copy(uuid.UUID(text).bytes_le)

    def call(target, position: int, *arguments: tuple) -> None:
        """Call the method at this position in the interface. Raises OSError."""
        types = [kind for kind, _ in arguments]
        method = ctypes.WINFUNCTYPE(ctypes.HRESULT, *types)(position, "method")
        method(target, *(value for _, value in arguments))

    text, number, pointer = wintypes.LPCWSTR, ctypes.c_int, ctypes.c_void_p
    ole32 = ctypes.OleDLL("ole32")  # raises OSError when a call fails
    ole32.CoInitialize(None)
    link, file = pointer(), pointer()
    try:
        ole32.CoCreateInstance(
            guid("00021401-0000-0000-c000-000000000046"),  # ShellLink
            None,
            1,  # in this process
            guid("000214f9-0000-0000-c000-000000000046"),  # IShellLinkW
            ctypes.byref(link),
        )
        call(link, 20, (text, str(program)))  # SetPath
        call(link, 9, (text, str(Path.home())))  # SetWorkingDirectory
        call(link, 7, (text, "Design and print labels"))  # SetDescription
        call(link, 17, (text, str(icon)), (number, 0))  # SetIconLocation
        persist_file = guid("0000010b-0000-0000-c000-000000000046")
        call(link, 0, (pointer, ctypes.addressof(persist_file)), (pointer, ctypes.addressof(file)))
        call(file, 6, (text, str(shortcut)), (number, 1))  # Save
    finally:
        for item in (file, link):
            if item:
                ctypes.WINFUNCTYPE(ctypes.c_ulong)(2, "Release")(item)
        ole32.CoUninitialize()
