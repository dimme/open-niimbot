import os
import sys
import threading

import pytest
from PIL import Image, ImageDraw

from open_niimbot.errors import CommunicationError, LabelError, PrinterBusy, PrinterFault, PrinterOff
from open_niimbot.printer import Printer, SerialTransport, open_printer
from open_niimbot.protocol import Cmd, Packet, PacketReader, encode_rows, pack_rows
from open_niimbot.simulator import SimulatedPrinter


def pattern(width=384, height=240):
    image = Image.new("1", (width, height), 1)
    draw = ImageDraw.Draw(image)
    draw.rectangle((10, 10, 200, 60), fill=0)
    draw.line((0, 100, width, 200), fill=0)
    draw.point([(width - 1, 0), (0, height - 1), (5, 90), (width - 1, 90)], fill=0)
    return image


def test_packets_match_bytes_captured_from_a_real_b1():
    assert Packet(Cmd.CONNECT).encode().hex() == "035555c10101c1aaaa"
    reader = PacketReader()
    packets = reader.feed(bytes.fromhex("5555c20103c0aaaa5555480210005aaaaa"))
    assert packets == [Packet(0xC2, b"\x03"), Packet(0x48, b"\x10\x00")]


def test_reader_handles_fragments_and_noise():
    good = Packet(0xB3, bytes([0x55, 0x55, 0xAA, 0xAA])).encode()
    damaged = bytearray(good)
    damaged[4] ^= 1
    stream = b"AT\r\n\x55" + bytes(damaged) + good + b"\x00" + good
    reader = PacketReader()
    packets = [p for i in range(len(stream)) for p in reader.feed(stream[i : i + 1])]
    assert packets == [Packet(0xB3, bytes([0x55, 0x55, 0xAA, 0xAA]))] * 2


def test_row_encoding():
    ink = bytes([0xFF] * 24 + [0] * 23 + [0x01])
    sparse = bytes([0x80] + [0] * 47)
    packets = list(encode_rows([bytes(48)] * 300 + [ink, ink, sparse], 384))
    assert [(p.cmd, p.data[:2]) for p in packets] == [
        (Cmd.ROW_EMPTY, b"\x00\x00"),
        (Cmd.ROW_EMPTY, b"\x00\xff"),
        (Cmd.ROW_BITMAP, b"\x01\x2c"),
        (Cmd.ROW_INDEXED, b"\x01\x2e"),
    ]
    assert packets[2].data[2:6] == bytes([128, 64, 1, 2])  # ink per third, repeats
    assert packets[3].data[6:] == b"\x00\x00"


@pytest.mark.parametrize("width", [384, 320, 317])
def test_printed_dots_equal_the_image(width):
    device = SimulatedPrinter()
    image = pattern(width)
    Printer(device).print_pages([image], copies=3)
    page = device.pages[0]
    assert device.copies == [3]
    assert page.crop((0, 0, width, 240)).tobytes() == image.tobytes()
    assert page.width % 8 == 0


def test_wide_labels_lose_the_same_on_both_sides():
    device = SimulatedPrinter()
    image = pattern(400)
    Printer(device).print_pages([image])
    assert device.pages[0].tobytes() == image.crop((8, 0, 392, 240)).tobytes()


def test_several_pages_and_progress():
    device = SimulatedPrinter()
    seen = []
    Printer(device).print_pages([pattern()] * 2, copies=2, progress=lambda *a: seen.append(a))
    assert device.copies == [2, 2]
    assert seen[-1] == (4, 4)
    assert device.commands[-1] == Cmd.PRINT_END


def test_status():
    status = Printer(SimulatedPrinter()).status()
    assert (status.firmware, status.battery, status.roll_total, status.roll_used) == (
        "6.19", 100, 96, 5,
    )  # fmt: skip
    assert status.lid_closed and status.labels_loaded


def test_switched_off_printer_is_recognised():
    device = SimulatedPrinter()
    device.switched_on = False
    with pytest.raises(PrinterOff, match="power button"):
        Printer(device)


@pytest.mark.parametrize("problem, message", [("lid_open", "lid"), ("no_labels", "no labels")])
def test_nothing_is_sent_when_the_printer_is_not_ready(problem, message):
    device = SimulatedPrinter()
    printer = Printer(device)
    setattr(device, problem, True)
    with pytest.raises(PrinterFault, match=message):
        printer.print_pages([pattern()])
    assert Cmd.PRINT_START not in device.commands


def test_fault_while_printing_ends_the_job():
    device = SimulatedPrinter()
    device.fault_after = 1
    with pytest.raises(PrinterFault, match="no labels"):
        Printer(device).print_pages([pattern()], copies=3)
    assert device.commands[-1] == Cmd.PRINT_END


def test_job_limits():
    printer = Printer(SimulatedPrinter())
    for options in ({"copies": 0}, {"copies": 501}, {"density": 6}):
        with pytest.raises(LabelError):
            printer.print_pages([pattern()], **options)


class PtyPrinter:
    """Puts the simulated printer behind a real serial device."""

    def __enter__(self):
        self.device = SimulatedPrinter()
        import tty

        self.master, slave = os.openpty()
        tty.setraw(slave)
        self.port, self.slave, self.running = os.ttyname(slave), slave, True
        self.thread = threading.Thread(target=self._run)
        self.thread.start()
        return self

    def _run(self):
        import select

        while self.running:
            if select.select([self.master], [], [], 0.02)[0]:
                self.device.write(os.read(self.master, 4096))
            if self.device._output:
                os.write(self.master, self.device.read(0))

    def __exit__(self, *_):
        self.running = False
        self.thread.join()
        os.close(self.master)
        os.close(self.slave)


@pytest.mark.skipif(sys.platform == "win32", reason="needs a Unix terminal")
def test_printing_and_locking_over_a_serial_port():
    with PtyPrinter() as pty:
        with open_printer(pty.port) as printer:
            printer.print_pages([pattern()])
            with pytest.raises(PrinterBusy):
                SerialTransport(pty.port, lock_timeout=0.2)
        with open_printer(pty.port, lock_timeout=0) as printer:
            assert printer.status().model == "B1"
        assert pty.device.pages[0].tobytes() == pattern().tobytes()


def test_silent_device():
    class Silent:
        def write(self, data): ...
        def read(self, timeout):
            import time

            time.sleep(timeout)
            return b""

    with pytest.raises(CommunicationError, match="does not respond"):
        Printer(Silent())


def test_pack_rows_pads_with_paper():
    columns, rows = pack_rows(Image.new("1", (9, 1), 0))
    assert (columns, rows) == (16, [b"\xff\x80"])
