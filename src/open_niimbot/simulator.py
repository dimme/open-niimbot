"""A pretend B1 that decodes print jobs into PNG files.

It understands the same bytes as the real printer, so jobs can be tested
without using up labels. Select it with ``--printer sim:DIRECTORY``.
"""

from __future__ import annotations

import time
from pathlib import Path

from PIL import Image

from .protocol import Cmd, Packet, PacketReader, Resp


class SimulatedPrinter:
    def __init__(self, directory: str | Path | None = None) -> None:
        self.directory = Path(directory) if directory else None
        self.pages: list[Image.Image] = []
        self.copies: list[int] = []
        self.commands: list[int] = []
        self.switched_on = True
        self.lid_open = False
        self.no_labels = False
        self.fault_after: int | None = None  # report a fault after this many labels
        self.closed = False
        self._reader = PacketReader()
        self._output = bytearray()
        self._rows: dict[int, bytes] = {}
        self._size = (0, 0, 0)
        self._printed = 0
        self._total = 0

    # Transport interface

    def write(self, data: bytes) -> None:
        if not self.switched_on:
            if b"#10003" in data:
                self._output += b"#10003:6.19*18#\r\n"
            return
        for packet in self._reader.feed(data):
            self._handle(packet)

    def read(self, timeout: float) -> bytes:
        if not self._output:
            time.sleep(min(timeout, 0.01))
        data, self._output = bytes(self._output), bytearray()
        return data

    def close(self) -> None:
        self.closed = True

    # Printer behaviour

    def _reply(self, cmd: int, data: bytes = b"\x01") -> None:
        self._output += Packet(cmd, data).encode()

    def _handle(self, packet: Packet) -> None:
        cmd, data = packet.cmd, packet.data
        self.commands.append(cmd)
        if cmd == Cmd.CONNECT:
            self._reply(Resp.CONNECT, b"\x03")
        elif cmd == Cmd.STATUS_DATA:
            self._reply(Resp.STATUS_DATA, bytes.fromhex("3030032000c80000000f010204019800"))
        elif cmd == Cmd.PRINTER_INFO:
            values = {8: b"\x10\x00", 9: b"\x06\x13", 10: b"\x04", 11: b"SIMULATED", 12: b"\x06\x01"}
            if data[0] in values:
                self._reply(Resp.PRINTER_INFO + data[0], values[data[0]])
            else:
                self._reply(Resp.NOT_SUPPORTED)
        elif cmd == Cmd.HEARTBEAT:
            state = bytes([0x20, 0x2B, 4, 0x47, self.lid_open, self.no_labels, 1, 0, 0])
            self._reply(Resp.HEARTBEAT_V2, state)
        elif cmd == Cmd.RFID_INFO:
            tag = bytes(8) + b"\x03123" + b"\x03ABC" + b"\x00\x60\x00\x05\x01"
            self._reply(Resp.RFID_INFO, tag)
        elif cmd == Cmd.SET_DENSITY:
            self._reply(Resp.SET_DENSITY)
        elif cmd == Cmd.SET_LABEL_TYPE:
            self._reply(Resp.SET_LABEL_TYPE)
        elif cmd == Cmd.PRINT_START:
            self._total, self._printed = int.from_bytes(data[:2], "big"), 0
            self._reply(Resp.PRINT_START)
        elif cmd == Cmd.PAGE_START:
            self._rows = {}
            self._reply(Resp.PAGE_START)
        elif cmd == Cmd.SET_PAGE_SIZE:
            self._size = tuple(int.from_bytes(data[i : i + 2], "big") for i in (0, 2, 4))
            self._reply(Resp.SET_PAGE_SIZE)
        elif cmd in (Cmd.ROW_EMPTY, Cmd.ROW_BITMAP, Cmd.ROW_INDEXED):
            self._store_row(cmd, data)
        elif cmd == Cmd.PAGE_END:
            self._finish_page()
            self._reply(Resp.PAGE_END)
        elif cmd == Cmd.PRINT_STATUS:
            self._report_progress()
        elif cmd == Cmd.PRINT_END:
            self._reply(Resp.PRINT_END)
        else:
            self._reply(Resp.NOT_SUPPORTED)

    def _store_row(self, cmd: int, data: bytes) -> None:
        stride = self._size[1] // 8
        index = int.from_bytes(data[:2], "big")
        if cmd == Cmd.ROW_EMPTY:
            repeat, row = data[2], bytes(stride)
        elif cmd == Cmd.ROW_BITMAP:
            repeat, row = data[5], data[6:]
        else:
            repeat, dots = data[5], bytearray(stride)
            if len(data) - 6 > 12:
                raise AssertionError("indexed row with more than 6 dots")
            for i in range(6, len(data), 2):
                dot = int.from_bytes(data[i : i + 2], "big")
                dots[dot // 8] |= 0x80 >> dot % 8
            row = bytes(dots)
        for offset in range(repeat):
            self._rows[index + offset] = row

    def _finish_page(self) -> None:
        height, width, copies = self._size
        if sorted(self._rows) != list(range(height)):
            raise AssertionError("the page has missing or extra rows")
        raw = bytes(byte ^ 0xFF for y in range(height) for byte in self._rows[y])
        page = Image.frombytes("1", (width, height), raw)
        self.pages.append(page)
        self.copies.append(copies)
        if self.directory:
            self.directory.mkdir(parents=True, exist_ok=True)
            name = f"label-{time.time_ns()}-x{copies}.png"
            page.save(self.directory / name, dpi=(203, 203))

    def _report_progress(self) -> None:
        fault = 0
        if self.fault_after is not None and self._printed >= self.fault_after:
            fault = 2
        elif self._printed < self._total:
            self._printed += 1
        progress = self._printed.to_bytes(2, "big")
        self._reply(Resp.PRINT_STATUS, progress + bytes([100, 100, 0, 0, fault, 0, 0, 0]))
