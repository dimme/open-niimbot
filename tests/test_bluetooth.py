"""Bluetooth, with bleak replaced by a simulated printer. No radio is used."""

from types import SimpleNamespace

import pytest
from bleak.exc import (
    BleakBluetoothNotAvailableError,
    BleakBluetoothNotAvailableReason,
    BleakError,
)
from PIL import Image, ImageDraw

from open_niimbot import bluetooth, printer
from open_niimbot.cli import main
from open_niimbot.errors import (
    BluetoothUnavailable,
    CommunicationError,
    PrinterBusy,
    PrinterNotFound,
)
from open_niimbot.printer import open_printer
from open_niimbot.simulator import SimulatedPrinter


class Radio:
    """What is in range, and how well it works."""

    def __init__(self):
        self.printers = {"B1-A1": SimulatedPrinter()}
        self.others = ["Hue Lamp", None]
        self.failed_connects = 0
        self.lose_after = None  # drop the connection after this many writes
        self.off = False
        self.write_size = 237
        self.writes = []  # (size, acknowledged)
        self.connected = 0


@pytest.fixture
def radio(monkeypatch):
    radio = Radio()

    class Scanner:
        def __init__(self, detected):
            self._detected = detected

        async def __aenter__(self):
            if radio.off:
                raise BleakBluetoothNotAvailableError(
                    "off", BleakBluetoothNotAvailableReason.POWERED_OFF
                )
            for number, name in enumerate([*radio.others, *radio.printers]):
                device = SimpleNamespace(name=name, address=f"AA:00:00:00:00:0{number}")
                self._detected(device, SimpleNamespace(local_name=name))

        async def __aexit__(self, *_): ...

    class Client:
        def __init__(self, device, disconnected_callback, timeout):
            self._device = radio.printers[device.name]
            self._disconnected = disconnected_callback
            channel = SimpleNamespace(max_write_without_response_size=radio.write_size)
            channels = {bluetooth.CHARACTERISTIC: channel}
            self.services = SimpleNamespace(get_characteristic=channels.get)

        async def connect(self):
            if radio.failed_connects:
                radio.failed_connects -= 1
                raise BleakError("connection aborted")
            radio.connected += 1

        async def disconnect(self):
            radio.connected -= 1
            self._disconnected(self)

        async def start_notify(self, _channel, callback):
            self._notify = callback

        async def write_gatt_char(self, _channel, data, response):
            radio.writes.append((len(data), response))
            if radio.lose_after is not None and len(radio.writes) > radio.lose_after:
                self._disconnected(self)
                return
            self._device.write(data)
            reply = self._device.read(0)
            for start in range(0, len(reply), 7):  # replies may come in pieces
                self._notify(None, bytearray(reply[start : start + 7]))

    monkeypatch.setattr(bluetooth, "BleakScanner", Scanner)
    monkeypatch.setattr(bluetooth, "BleakClient", Client)
    monkeypatch.setattr(bluetooth, "SCAN_TIMEOUT", 0.05)
    monkeypatch.setattr(bluetooth, "SCAN_EXTRA", 0)
    monkeypatch.setattr(bluetooth, "WRITE_INTERVAL", 0)
    monkeypatch.setattr(printer, "find_ports", lambda: [])
    return radio


def pattern():
    image = Image.new("1", (384, 240), 1)
    ImageDraw.Draw(image).line((0, 0, 383, 239), fill=0, width=9)
    return image


@pytest.mark.parametrize("write_size", [237, 20])
def test_print(radio, write_size):
    radio.write_size = write_size
    with open_printer("bt:B1-A1") as device:
        device.print_pages([pattern()], copies=2)
    page = radio.printers["B1-A1"].pages[0]
    assert page.tobytes() == pattern().tobytes()
    assert max(size for size, _ in radio.writes) <= write_size
    acknowledged = [index for index, (_, response) in enumerate(radio.writes, 1) if response]
    assert acknowledged == list(range(16, len(radio.writes) + 1, 16))
    assert radio.connected == 0


@pytest.mark.parametrize("port", [None, "bt", "bt:", "bt:b1-a1", "bt:aa:00:00:00:00:02"])
def test_ways_to_choose_the_printer(radio, port):
    with open_printer(port) as device:
        assert device.status().port == "bt:B1-A1"


def test_usb_goes_first(radio, monkeypatch):
    opened = []

    def serial(port, lock_timeout):
        opened.append(port)
        return SimulatedPrinter()

    monkeypatch.setattr(printer, "find_ports", lambda: ["/dev/ttyACM0"])
    monkeypatch.setattr(printer, "SerialTransport", serial)
    with open_printer() as device:
        assert device.port == "/dev/ttyACM0"
    assert opened == ["/dev/ttyACM0"] and radio.writes == []


def test_several_printers_need_a_choice(radio):
    radio.printers["B1-B2"] = SimulatedPrinter()
    with pytest.raises(PrinterNotFound, match="bt:B1-A1, bt:B1-B2"), open_printer():
        pass
    with open_printer("bt:B1-B2") as device:
        assert device.port == "bt:B1-B2"


def test_not_found_and_switched_off(radio):
    with pytest.raises(PrinterNotFound, match="B1-X was not found"), open_printer("bt:B1-X"):
        pass
    radio.off = True
    with pytest.raises(BluetoothUnavailable, match="on USB. Bluetooth is switched off"):
        with open_printer():
            pass


def test_connecting_is_tried_again(radio):
    radio.failed_connects = 2
    with open_printer() as device:
        assert device.status().battery == 100
    radio.failed_connects = 3
    with pytest.raises(CommunicationError, match="connection aborted"), open_printer():
        pass


def test_lost_connection_is_reported(radio):
    radio.lose_after = 20
    with pytest.raises(CommunicationError, match="Lost the Bluetooth connection"):
        with open_printer() as device:
            device.print_pages([pattern()])


def test_programs_take_turns(radio):
    with open_printer():
        with pytest.raises(PrinterBusy), open_printer(lock_timeout=0):
            pass
        assert radio.connected == 1
    with open_printer(lock_timeout=0):
        pass


def test_list_printers(radio, monkeypatch, capsys):
    monkeypatch.setattr("open_niimbot.cli.find_ports", lambda: ["/dev/ttyACM0"])
    assert main(["printers"]) == 0
    assert capsys.readouterr().out == "/dev/ttyACM0  (USB)\nbt:B1-A1  (Bluetooth)\n"
    radio.off = True
    assert main(["printers"]) == 0
    output = capsys.readouterr()
    assert output.out == "/dev/ttyACM0  (USB)\n"
    assert "switched off" in output.err
