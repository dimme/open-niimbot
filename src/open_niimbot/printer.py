"""Talking to a printer: discovery, status and the B1 print sequence."""

from __future__ import annotations

import time
from collections.abc import Callable, Iterator, Sequence
from contextlib import contextmanager
from dataclasses import asdict, dataclass
from typing import Protocol

import serial
from PIL import Image
from serial.tools import list_ports

from .errors import (
    BluetoothUnavailable,
    CommunicationError,
    LabelError,
    NiimbotError,
    PrinterBusy,
    PrinterFault,
    PrinterNotFound,
    PrinterOff,
)
from .protocol import (
    Cmd,
    Info,
    LabelType,
    Packet,
    PacketReader,
    Resp,
    describe_fault,
    encode_rows,
    pack_rows,
    u16,
)

USB_VENDOR_ID = 0x3513
MODEL_B1 = 4096
HEAD_DOTS = 384
DENSITIES = range(1, 6)
MAX_PAGES = 500

REPLY_TIMEOUT = 1.0
# The printer may hold back a reply while it works through earlier pages.
PAGE_TIMEOUT = 10.0
STALL_TIMEOUT = 15.0
STATUS_INTERVAL = 0.2


class Transport(Protocol):
    def write(self, data: bytes) -> None: ...
    def read(self, timeout: float) -> bytes: ...
    def close(self) -> None: ...


class SerialTransport:
    def __init__(self, port: str, lock_timeout: float) -> None:
        deadline = time.monotonic() + lock_timeout
        while True:
            try:
                self._serial = serial.Serial(port, 115200, write_timeout=10, exclusive=True)
                break
            except serial.SerialException as error:
                text = str(error).lower()
                if "lock" not in text and "busy" not in text:
                    if "permission" in text:
                        raise CommunicationError(
                            f"No permission to open {port}. On Linux, add yourself to the "
                            "'dialout' group and log in again."
                        ) from error
                    raise PrinterNotFound(f"Could not open {port}: {error}") from error
                if time.monotonic() >= deadline:
                    raise PrinterBusy("The printer is in use by another program.") from error
                time.sleep(0.1)

    def write(self, data: bytes) -> None:
        try:
            self._serial.write(data)
        except serial.SerialException as error:
            raise CommunicationError(f"Lost the connection to the printer: {error}") from error

    def read(self, timeout: float) -> bytes:
        try:
            self._serial.timeout = timeout
            return self._serial.read(max(1, self._serial.in_waiting))
        except (serial.SerialException, OSError) as error:
            raise CommunicationError(f"Lost the connection to the printer: {error}") from error

    def close(self) -> None:
        self._serial.close()


@dataclass
class Status:
    port: str
    model: str
    serial: str
    firmware: str
    hardware: str
    battery: int | None = None
    lid_closed: bool | None = None
    labels_loaded: bool | None = None
    roll_total: int | None = None
    roll_used: int | None = None

    def to_dict(self) -> dict:
        return asdict(self)


Progress = Callable[[int, int], None]


class Printer:
    def __init__(self, transport: Transport, port: str = "") -> None:
        self.port = port
        self._transport = transport
        self._reader = PacketReader()
        self._pending: list[Packet] = []
        self._handshake()

    def close(self) -> None:
        self._transport.close()

    # Status

    def status(self) -> Status:
        status = Status(
            port=self.port,
            model="B1",
            serial=self._info(Info.SERIAL).decode("ascii", "replace"),
            firmware=_version(self._info(Info.FIRMWARE)),
            hardware=_version(self._info(Info.HARDWARE)),
        )
        status.battery, status.lid_closed, status.labels_loaded = self._heartbeat()
        status.roll_total, status.roll_used = self._roll()
        return status

    def _info(self, item: Info) -> bytes:
        return self._request(Cmd.PRINTER_INFO, bytes([item]), Resp.PRINTER_INFO + item)

    def _heartbeat(self) -> tuple[int | None, bool | None, bool | None]:
        """Return (battery percent, lid closed, labels loaded)."""
        kind = 4 if self._protocol_version >= 3 else 1
        reply = self._exchange(
            Cmd.HEARTBEAT, bytes([kind]), (Resp.HEARTBEAT_V1, Resp.HEARTBEAT_V2), REPLY_TIMEOUT
        )
        data = reply.data
        if reply.cmd == Resp.HEARTBEAT_V2 and len(data) >= 9:
            battery, lid, paper = data[2], data[4], data[5]
        elif reply.cmd == Resp.HEARTBEAT_V1 and len(data) == 13:
            lid, battery, paper = data[9], data[10], data[11]
        else:
            return None, None, None
        return battery * 25 if battery <= 4 else battery, lid == 0, paper == 0

    def _roll(self) -> tuple[int | None, int | None]:
        """Return (labels on a new roll, labels used) from the roll's RFID tag."""
        data = self._request(Cmd.RFID_INFO, b"\x01", Resp.RFID_INFO)
        if len(data) == 1:
            return None, None
        try:
            position = 8
            for _ in range(2):  # barcode and serial number, length prefixed
                position += 1 + data[position]
            counters = data[position : position + 4]
            if len(counters) < 4:
                return None, None
            return int.from_bytes(counters[:2], "big"), int.from_bytes(counters[2:], "big")
        except IndexError:
            return None, None

    # Printing

    def print_pages(
        self,
        images: Sequence[Image.Image],
        *,
        copies: int = 1,
        density: int = 3,
        label_type: LabelType = LabelType.GAPS,
        progress: Progress | None = None,
    ) -> None:
        """Print images one after another, each ``copies`` times.

        Returns once every label has left the printer. ``progress`` receives
        (labels done, labels in total).
        """
        total = len(images) * copies
        if not images or copies < 1:
            raise LabelError("There is nothing to print.")
        if total > MAX_PAGES:
            raise LabelError(f"A single job is limited to {MAX_PAGES} labels, this one has {total}.")
        if density not in DENSITIES:
            raise LabelError("Density must be between 1 and 5.")
        pages = [pack_rows(_fit_head(image)) for image in images]

        _, lid_closed, loaded = self._heartbeat()
        if lid_closed is False:
            raise PrinterFault("The printer lid is open.")
        if loaded is False:
            raise PrinterFault("There are no labels loaded.")

        self._command(Cmd.SET_DENSITY, bytes([density]), Resp.SET_DENSITY)
        self._command(Cmd.SET_LABEL_TYPE, bytes([label_type]), Resp.SET_LABEL_TYPE)
        self._command(Cmd.PRINT_START, u16(total) + bytes(5), Resp.PRINT_START)
        try:
            for columns, rows in pages:
                self._command(Cmd.PAGE_START, b"\x01", Resp.PAGE_START, PAGE_TIMEOUT)
                size = u16(len(rows)) + u16(columns) + u16(copies)
                self._command(Cmd.SET_PAGE_SIZE, size, Resp.SET_PAGE_SIZE, PAGE_TIMEOUT)
                for packet in encode_rows(rows, HEAD_DOTS):
                    self._transport.write(packet.encode())
                self._command(Cmd.PAGE_END, b"\x01", Resp.PAGE_END, PAGE_TIMEOUT)
            self._wait_until_printed(total, progress)
        except BaseException:
            # Leave the printer ready for the next job, and keep the real error.
            try:
                self._request(Cmd.PRINT_END, b"\x01", Resp.PRINT_END)
            except NiimbotError:
                pass
            raise
        self._finish()

    def _wait_until_printed(self, total: int, progress: Progress | None) -> None:
        last = None
        deadline = time.monotonic() + STALL_TIMEOUT
        while True:
            data = self._request(Cmd.PRINT_STATUS, b"\x01", Resp.PRINT_STATUS, timeout=5.0)
            if len(data) < 4:
                raise CommunicationError("The printer sent an incomplete status.")
            if len(data) == 10 and data[6]:
                raise PrinterFault(f"Printing stopped: {describe_fault(data[6])}.")
            page = int.from_bytes(data[:2], "big")
            if data[:4] != last:
                if progress and (last is None or last[:2] != data[:2]):
                    progress(min(page, total), total)
                last = data[:4]
                deadline = time.monotonic() + STALL_TIMEOUT
            if page >= total:
                return
            if time.monotonic() > deadline:
                raise PrinterFault(f"Printing stalled after {page} of {total} labels.")
            time.sleep(STATUS_INTERVAL)

    def _finish(self) -> None:
        # The reply is 0 while the last label is still feeding out.
        deadline = time.monotonic() + PAGE_TIMEOUT
        while self._request(Cmd.PRINT_END, b"\x01", Resp.PRINT_END, timeout=5.0)[:1] != b"\x01":
            if time.monotonic() > deadline:
                raise CommunicationError("The printer did not confirm the end of the job.")
            time.sleep(STATUS_INTERVAL)

    # Requests

    def _handshake(self) -> None:
        for attempt in range(3):
            try:
                reply = self._request(Cmd.CONNECT, b"\x01", Resp.CONNECT, timeout=0.5)
                break
            except CommunicationError:
                if attempt == 0:
                    self._check_switched_on()
        else:
            raise CommunicationError(
                "The printer does not respond. Switch it off and on, then try again."
            )
        model = int.from_bytes(self._info(Info.MODEL).ljust(2, b"\0"), "big")
        if model != MODEL_B1:
            raise CommunicationError(f"This printer (model id {model}) is not a Niimbot B1.")
        self._protocol_version = 0
        if reply[:1] == b"\x03":
            data = self._request(Cmd.STATUS_DATA, b"\x01", Resp.STATUS_DATA)
            if len(data) >= 13 and data[11] * 100 + data[12] >= 204:
                self._protocol_version = 3

    def _check_switched_on(self) -> None:
        """Tell a printer that is only charging apart from one that hangs.

        A B1 that is switched off still shows up on USB. It ignores normal
        packets then, but answers plain text queries such as this one.
        """
        self._transport.write(b"#10003")
        answer = b""
        deadline = time.monotonic() + 0.5
        while time.monotonic() < deadline:
            answer += self._transport.read(0.1)
            if b"#10003:" in answer:
                raise PrinterOff(
                    "The printer is switched off (it is only charging). "
                    "Press its power button and try again."
                )

    def _command(self, cmd: Cmd, data: bytes, expect: int, timeout: float = REPLY_TIMEOUT) -> None:
        if self._request(cmd, data, expect, timeout=timeout)[:1] == b"\x00":
            raise PrinterFault(f"The printer refused the {cmd.name.lower()} command.")

    def _request(
        self, cmd: Cmd, data: bytes, expect: int, timeout: float = REPLY_TIMEOUT
    ) -> bytes:
        return self._exchange(cmd, data, (expect,), timeout).data

    def _exchange(
        self, cmd: Cmd, data: bytes, expect: tuple[int, ...], timeout: float
    ) -> Packet:
        """Send a packet and wait for one of the expected replies."""
        self._transport.write(Packet(cmd, data).encode())
        deadline = time.monotonic() + timeout
        while True:
            while self._pending:
                packet = self._pending.pop(0)
                if packet.cmd == Resp.PRINT_ERROR:
                    code = packet.data[0] if packet.data else 0
                    raise PrinterFault(f"The printer reports that {describe_fault(code)}.")
                if packet.cmd in expect:
                    return packet
                if packet.cmd == Resp.NOT_SUPPORTED:
                    raise CommunicationError(f"The printer does not support command {cmd:#04x}.")
                # Anything else is an unsolicited notice, such as a row check.
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise CommunicationError("The printer did not reply in time.")
            self._pending += self._reader.feed(self._transport.read(min(remaining, 0.25)))


def _version(data: bytes) -> str:
    return f"{data[0]}.{data[1]:02d}" if len(data) == 2 else data.hex()


def _fit_head(image: Image.Image) -> Image.Image:
    """Trim the sides that lie outside the print head, evenly.

    The head covers 48 mm, so 50 mm labels keep a 1 mm blank edge each side.
    """
    excess = image.width - HEAD_DOTS
    if excess <= 0:
        return image
    left = excess // 2
    return image.crop((left, 0, left + HEAD_DOTS, image.height))


def find_ports() -> list[str]:
    """Return the serial ports of printers connected with a USB cable."""
    return sorted(port.device for port in list_ports.comports() if port.vid == USB_VENDOR_ID)


@contextmanager
def open_printer(port: str | None = None, lock_timeout: float = 30.0) -> Iterator[Printer]:
    """Open the printer for one job and release it afterwards.

    The printer is locked while open, so the command line and the app can share
    it and simply wait for each other. ``port`` is one of:

    * nothing: the printer on USB, or else the one in Bluetooth range
    * a serial port, such as ``/dev/ttyACM0``
    * ``bt:NAME``, a Bluetooth name or address, or ``bt`` for the only one in range
    * ``sim:DIRECTORY``, a simulated printer that writes PNG files
    """
    port, transport = _connect(port, lock_timeout)
    try:
        yield Printer(transport, port)
    finally:
        transport.close()


def _connect(port: str | None, lock_timeout: float) -> tuple[str, Transport]:
    if port and port.startswith("sim:"):
        from .simulator import SimulatedPrinter

        return port, SimulatedPrinter(port.removeprefix("sim:") or ".")
    if port and (port == "bt" or port.startswith("bt:")):
        return _connect_bluetooth(port[3:] or None, lock_timeout)
    if port:
        return port, SerialTransport(port, lock_timeout)
    ports = find_ports()
    if len(ports) > 1:
        raise PrinterNotFound(
            f"Several printers found ({', '.join(ports)}). Choose one with --printer."
        )
    if ports:
        return ports[0], SerialTransport(ports[0], lock_timeout)
    try:
        return _connect_bluetooth(None, lock_timeout)
    except BluetoothUnavailable as error:
        raise BluetoothUnavailable(f"No Niimbot printer found on USB. {error}") from error


def _connect_bluetooth(name: str | None, lock_timeout: float) -> tuple[str, Transport]:
    from .bluetooth import BluetoothTransport  # slow to load, and often not needed

    transport = BluetoothTransport(name, lock_timeout)
    return f"bt:{transport.name}", transport
