"""Niimbot wire protocol: framing, commands and raster encoding.

A frame is ``55 55 CMD LEN DATA... XOR AA AA`` where XOR covers CMD, LEN and
DATA. Multi-byte numbers are big endian. The format was worked out by the
community, see https://printers.niim.blue/interfacing/proto/
"""

from __future__ import annotations

from collections.abc import Iterator
from dataclasses import dataclass
from enum import IntEnum

from PIL import Image

HEAD = b"\x55\x55"
TAIL = b"\xaa\xaa"
_OVERHEAD = 7


class Cmd(IntEnum):
    PRINT_START = 0x01
    PAGE_START = 0x03
    SET_PAGE_SIZE = 0x13
    RFID_INFO = 0x1A
    SET_DENSITY = 0x21
    SET_LABEL_TYPE = 0x23
    PRINTER_INFO = 0x40
    ROW_INDEXED = 0x83
    ROW_EMPTY = 0x84
    ROW_BITMAP = 0x85
    PRINT_STATUS = 0xA3
    STATUS_DATA = 0xA5
    CONNECT = 0xC1
    HEARTBEAT = 0xDC
    PAGE_END = 0xE3
    PRINT_END = 0xF3


class Resp(IntEnum):
    NOT_SUPPORTED = 0x00
    PRINT_START = 0x02
    PAGE_START = 0x04
    SET_PAGE_SIZE = 0x14
    RFID_INFO = 0x1B
    SET_DENSITY = 0x31
    SET_LABEL_TYPE = 0x33
    PRINTER_INFO = 0x40  # plus the requested item
    PRINT_STATUS = 0xB3
    STATUS_DATA = 0xB5
    CONNECT = 0xC2
    HEARTBEAT_V2 = 0xD9
    PRINT_ERROR = 0xDB
    HEARTBEAT_V1 = 0xDD
    PAGE_END = 0xE4
    PRINT_END = 0xF4


class Info(IntEnum):
    MODEL = 0x08
    FIRMWARE = 0x09
    BATTERY = 0x0A
    SERIAL = 0x0B
    HARDWARE = 0x0C


class LabelType(IntEnum):
    GAPS = 1
    BLACK_MARK = 2
    TRANSPARENT = 5


FAULTS = {
    1: "the lid is open",
    2: "there are no labels loaded",
    3: "the battery is too low",
    4: "there is a battery problem",
    5: "printing was cancelled on the printer",
    6: "the print data was rejected",
    7: "the print head is too hot, let it cool down",
    8: "the labels did not feed correctly",
    9: "the printer is busy",
    10: "the print head was not detected",
    11: "the printer is too cold",
    12: "the print head is loose",
    16: "this label type is not accepted",
    19: "the density could not be set",
    50: "the page was rejected",
    52: "the printer timed out waiting for data",
}


def describe_fault(code: int) -> str:
    return FAULTS.get(code, f"unknown error {code}")


@dataclass(frozen=True)
class Packet:
    cmd: int
    data: bytes = b"\x01"

    def encode(self) -> bytes:
        if len(self.data) > 0xFF:
            raise ValueError("packet data is limited to 255 bytes")
        body = bytes([self.cmd, len(self.data)]) + self.data
        checksum = 0
        for byte in body:
            checksum ^= byte
        frame = HEAD + body + bytes([checksum]) + TAIL
        # The connect packet alone carries an extra leading byte.
        return b"\x03" + frame if self.cmd == Cmd.CONNECT else frame


class PacketReader:
    """Reassembles packets from a byte stream, skipping anything damaged."""

    def __init__(self) -> None:
        self._buffer = bytearray()

    def feed(self, data: bytes) -> list[Packet]:
        self._buffer += data
        packets = []
        while True:
            start = self._buffer.find(HEAD)
            if start < 0:
                # Keep a trailing 0x55, it may be half of the next header.
                keep = 1 if self._buffer.endswith(b"\x55") else 0
                del self._buffer[: len(self._buffer) - keep]
                return packets
            del self._buffer[:start]
            if len(self._buffer) < 4:
                return packets
            if self._buffer[2] == 0x55:
                # No command is 0x55, so a stray byte came before the header.
                del self._buffer[:1]
                continue
            size = self._buffer[3] + _OVERHEAD
            if len(self._buffer) < size:
                return packets
            frame = bytes(self._buffer[:size])
            packet = Packet(frame[2], frame[4:-3])
            checksum = 0
            for byte in frame[2:-3]:
                checksum ^= byte
            if frame[-2:] == TAIL and frame[-3] == checksum:
                packets.append(packet)
                del self._buffer[:size]
            else:
                del self._buffer[:1]


def u16(value: int) -> bytes:
    return value.to_bytes(2, "big")


def pack_rows(image: Image.Image) -> tuple[int, list[bytes]]:
    """Return (columns, rows) with one bit per dot, set where ink goes.

    The column count is padded to whole bytes, as the printer expects.
    """
    image = image.convert("1", dither=Image.Dither.NONE)
    stride = (image.width + 7) // 8
    padded = Image.new("1", (stride * 8, image.height), 1)
    padded.paste(image, (0, 0))
    raw = bytes(byte ^ 0xFF for byte in padded.tobytes())
    return stride * 8, [raw[i : i + stride] for i in range(0, len(raw), stride)]


def encode_rows(rows: list[bytes], head_dots: int) -> Iterator[Packet]:
    """Encode raster rows, merging identical neighbours into repeats."""
    index = 0
    while index < len(rows):
        row = rows[index]
        repeat = 1
        while repeat < 255 and index + repeat < len(rows) and rows[index + repeat] == row:
            repeat += 1
        yield _encode_row(index, repeat, row, head_dots)
        index += repeat


def _encode_row(index: int, repeat: int, row: bytes, head_dots: int) -> Packet:
    total = sum(byte.bit_count() for byte in row)
    if total == 0:
        return Packet(Cmd.ROW_EMPTY, u16(index) + bytes([repeat]))
    # Ink dots under each third of the print head.
    chunk = head_dots // 8 // 3
    counts = bytes(
        sum(byte.bit_count() for byte in row[i * chunk : (i + 1) * chunk]) for i in range(3)
    )
    header = u16(index) + counts + bytes([repeat])
    # Sparse rows are sent as dot positions. The limit matters: the printer is
    # reported to switch itself off when an indexed row has more than 6 dots.
    if total <= 6:
        dots = [
            byte_no * 8 + bit
            for byte_no, byte in enumerate(row)
            for bit in range(8)
            if byte & (0x80 >> bit)
        ]
        return Packet(Cmd.ROW_INDEXED, header + b"".join(u16(dot) for dot in dots))
    return Packet(Cmd.ROW_BITMAP, header + row)
