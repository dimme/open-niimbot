"""Bluetooth Low Energy connection to a printer.

The printer speaks the same protocol as over USB, through one characteristic
that takes writes and sends its replies as notifications. No pairing is needed.
Printers are told apart by the name they advertise, such as B1-A123456789.
"""

from __future__ import annotations

import asyncio
import queue
import sys
import threading
import time
from collections.abc import Coroutine, Iterator
from contextlib import contextmanager
from typing import Any

from bleak import BleakClient, BleakScanner
from bleak.backends.device import BLEDevice
from bleak.exc import BleakBluetoothNotAvailableError, BleakError

from . import store
from .errors import BluetoothUnavailable, CommunicationError, PrinterBusy, PrinterNotFound

CHARACTERISTIC = "bef8d6c9-9c21-4c9e-b632-bd58c1009f9f"
NAME_PREFIX = "B1-"

SCAN_TIMEOUT = 8.0
SCAN_EXTRA = 1.5  # keep looking this long after the first printer, for others
CONNECT_TIMEOUT = 10.0
CONNECT_ATTEMPTS = 3
WRITE_TIMEOUT = 10.0
WRITE_INTERVAL = 0.01  # the pace niimbluelib uses
# Most writes are not acknowledged, which is fast but lets data pile up on this
# side. An acknowledged one now and then waits until the printer has caught up.
ACKNOWLEDGE_EVERY = 16


def find_names(lock_timeout: float = 30.0) -> list[str]:
    """Return the names of the printers in range."""
    lock = _Lock(lock_timeout)
    try:
        with _readable_errors():
            return sorted(name for name, _ in asyncio.run(_scan(None)))
    finally:
        lock.release()


class BluetoothTransport:
    """A connection to the printer with this name or address, or to the only one.

    Bluetooth runs on an event loop in a thread of its own, so that the rest of
    the program can use the same blocking calls as for USB.
    """

    def __init__(self, wanted: str | None, lock_timeout: float) -> None:
        self.name = wanted or ""
        self._client: BleakClient | None = None
        self._received: queue.SimpleQueue[bytes] = queue.SimpleQueue()
        self._lost = False
        self._writes = 0
        self._next_write = 0.0
        self._lock = _Lock(lock_timeout)
        ready = threading.Event()
        self._thread = threading.Thread(
            target=lambda: asyncio.run(self._serve(ready)), name="bluetooth", daemon=True
        )
        self._thread.start()
        ready.wait()
        try:
            self._run(self._connect(wanted))
        except BaseException:
            self.close()
            raise

    def write(self, data: bytes) -> None:
        if self._lost:
            raise CommunicationError("Lost the Bluetooth connection to the printer.")
        self._run(self._write(data))

    def read(self, timeout: float) -> bytes:
        data = b""
        try:
            data = self._received.get(timeout=timeout)
            while True:
                data += self._received.get_nowait()
        except queue.Empty:
            pass
        if self._lost and not data:
            raise CommunicationError("Lost the Bluetooth connection to the printer.")
        return data

    def close(self) -> None:
        try:
            if self._client:
                self._run(self._client.disconnect())
        except CommunicationError:
            pass  # it is gone either way
        finally:
            self._loop.call_soon_threadsafe(self._stop.set)
            self._thread.join()
            self._lock.release()

    # On the event loop

    async def _serve(self, ready: threading.Event) -> None:
        self._loop = asyncio.get_running_loop()
        self._stop = asyncio.Event()
        ready.set()
        await self._stop.wait()

    def _run(self, work: Coroutine[Any, Any, None]) -> None:
        future = asyncio.run_coroutine_threadsafe(work, self._loop)
        try:
            with _readable_errors():
                future.result()
        except BaseException:
            future.cancel()
            raise

    async def _connect(self, wanted: str | None) -> None:
        found = await _scan(wanted)
        if not found:
            subject = f"The printer {wanted} was not found" if wanted else "No Niimbot printer found"
            raise PrinterNotFound(
                f"{subject} over Bluetooth. Is it switched on, and not connected to a phone?"
            )
        if len(found) > 1:
            names = ", ".join(f"bt:{name}" for name, _ in found)
            raise PrinterNotFound(f"Several printers found ({names}). Choose one with --printer.")
        self.name, device = found[0]
        for attempt in range(1, CONNECT_ATTEMPTS + 1):
            self._lost = False
            self._client = BleakClient(
                device, disconnected_callback=self._disconnected, timeout=CONNECT_TIMEOUT
            )
            try:
                await self._client.connect()
                break
            except (BleakError, OSError):
                # Radio links often fail at first and work a moment later.
                if attempt == CONNECT_ATTEMPTS:
                    raise
                await asyncio.sleep(0.5)
        channel = self._client.services.get_characteristic(CHARACTERISTIC)
        if channel is None:
            raise CommunicationError(f"{self.name} does not offer the Niimbot print service.")
        self._channel = channel
        await self._client.start_notify(channel, self._notified)

    def _notified(self, _sender: object, data: bytearray) -> None:
        self._received.put(bytes(data))

    def _disconnected(self, _client: BleakClient) -> None:
        self._lost = True
        self._received.put(b"")  # wakes up a waiting read

    async def _write(self, data: bytes) -> None:
        assert self._client
        size = self._channel.max_write_without_response_size
        async with asyncio.timeout(WRITE_TIMEOUT):
            for start in range(0, len(data), size):
                await asyncio.sleep(self._next_write - time.monotonic())
                self._writes += 1
                await self._client.write_gatt_char(
                    self._channel,
                    data[start : start + size],
                    response=self._writes % ACKNOWLEDGE_EVERY == 0,
                )
                self._next_write = time.monotonic() + WRITE_INTERVAL


async def _scan(wanted: str | None) -> list[tuple[str, BLEDevice]]:
    """Look for one printer by name or address, or for all of them."""
    found: dict[str, tuple[str, BLEDevice]] = {}
    seen = asyncio.Event()

    def detected(device: BLEDevice, advertisement) -> None:
        name = advertisement.local_name or device.name or ""
        if wanted:
            match = wanted.lower() in (name.lower(), device.address.lower())
        else:
            match = name.startswith(NAME_PREFIX)
        if match:
            found[device.address] = (name or device.address, device)
            seen.set()

    async with BleakScanner(detected):
        try:
            async with asyncio.timeout(SCAN_TIMEOUT):
                await seen.wait()
        except TimeoutError:
            return []
        if not wanted:
            await asyncio.sleep(SCAN_EXTRA)
    return list(found.values())


@contextmanager
def _readable_errors() -> Iterator[None]:
    try:
        yield
    except BleakBluetoothNotAvailableError as error:
        raise BluetoothUnavailable("Bluetooth is switched off or not available.") from error
    except TimeoutError as error:
        raise CommunicationError("The printer did not answer over Bluetooth in time.") from error
    except (BleakError, OSError, EOFError) as error:
        raise CommunicationError(f"Bluetooth problem: {error}") from error


class _Lock:
    """Makes programs take turns, like the lock on a serial port does.

    Without it a second program would share the connection of the first, mix up
    its replies and cut it off when done.
    """

    def __init__(self, timeout: float) -> None:
        path = store.config_dir() / ".bluetooth.lock"
        path.parent.mkdir(parents=True, exist_ok=True)
        self._file = open(path, "a+b")
        deadline = time.monotonic() + timeout
        while not self._try():
            if time.monotonic() >= deadline:
                self.release()
                raise PrinterBusy("The printer is in use by another program.")
            time.sleep(0.1)

    def _try(self) -> bool:
        if sys.platform == "win32":
            import msvcrt

            self._file.seek(0)
            try:
                msvcrt.locking(self._file.fileno(), msvcrt.LK_NBLCK, 1)
            except OSError:  # the error code differs between systems
                return False
        else:
            import fcntl

            try:
                fcntl.flock(self._file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return False
        return True

    def release(self) -> None:
        self._file.close()
