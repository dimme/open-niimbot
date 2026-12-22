"""The web agent: lets approved websites print on the local printer.

A web page cannot reach a USB printer by itself, so it talks to this small
HTTP server on the visitor's own computer. Three rules keep it safe:

* It listens on 127.0.0.1 only, so other computers cannot reach it.
* Browsers attach the website's address to every request (the Origin header)
  and pages cannot forge it. Only addresses the user approved are served.
* The Host header must be local, which defeats DNS rebinding.
"""

from __future__ import annotations

import json
import sys
import threading
import time
import uuid
from collections import OrderedDict
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from queue import Queue
from typing import Any

from PIL import Image

from . import __version__, store
from .errors import LabelError, NiimbotError, PrinterBusy
from .label import Label, Picture
from .printer import MAX_PAGES, open_printer
from .protocol import LabelType
from .render import render, to_png

MAX_BODY = 10 * 1024 * 1024
MAX_WAITING_JOBS = 100
KEPT_JOBS = 200
STATUS_CACHE_SECONDS = 2.0


@dataclass
class Job:
    images: list[Image.Image]
    copies: int
    density: int
    label_type: LabelType
    id: str = field(default_factory=lambda: uuid.uuid4().hex)
    state: str = "queued"  # queued, printing, done, failed
    done: int = 0
    error: dict | None = None

    @property
    def total(self) -> int:
        return len(self.images) * self.copies

    def to_dict(self) -> dict:
        return {
            "id": self.id,
            "state": self.state,
            "done": self.done,
            "total": self.total,
            "error": self.error,
        }


def describe_error(error: Exception) -> dict:
    if isinstance(error, NiimbotError):
        return {"code": error.code, "message": str(error)}
    print(f"Unexpected error: {error!r}", file=sys.stderr)
    return {"code": "internal_error", "message": "Something went wrong in the print agent."}


class PrintQueue:
    """Prints jobs one at a time and remembers how recent ones went."""

    def __init__(self, port: str | None) -> None:
        self._port = port
        self._jobs: OrderedDict[str, Job] = OrderedDict()
        self._queue: Queue[Job] = Queue(MAX_WAITING_JOBS)
        self._lock = threading.Lock()
        self._status: tuple[float, dict] | None = None
        self._active = False
        threading.Thread(target=self._work, daemon=True).start()

    def _printer_port(self) -> str | None:
        return self._port or store.Config.load().printer

    def add(self, job: Job) -> None:
        with self._lock:
            if self._queue.full():
                raise PrinterBusy("Too many print jobs are waiting.")
            self._jobs[job.id] = job
            finished = [j.id for j in self._jobs.values() if j.state in ("done", "failed")]
            for job_id in finished[: max(0, len(self._jobs) - KEPT_JOBS)]:
                del self._jobs[job_id]
            self._queue.put_nowait(job)

    def get(self, job_id: str) -> Job | None:
        return self._jobs.get(job_id)

    def _work(self) -> None:
        while True:
            job = self._queue.get()
            self._active = True
            job.state = "printing"

            def progress(done: int, _total: int, job: Job = job) -> None:
                job.done = done

            try:
                with open_printer(self._printer_port()) as printer:
                    printer.print_pages(
                        job.images,
                        copies=job.copies,
                        density=job.density,
                        label_type=job.label_type,
                        progress=progress,
                    )
                job.done = job.total
                job.state = "done"
            except Exception as error:  # one bad job must not stop the queue
                job.error = describe_error(error)
                job.state = "failed"
            finally:
                self._active = False
                self._status = None

    def printer_status(self) -> dict:
        """Return the printer state: ready, printing, attention or unavailable."""
        if self._active:
            return {"state": "printing"}
        cached = self._status
        if cached and time.monotonic() - cached[0] < STATUS_CACHE_SECONDS:
            return cached[1]
        try:
            with open_printer(self._printer_port(), lock_timeout=0) as printer:
                details = printer.status()
            ready = details.lid_closed is not False and details.labels_loaded is not False
            result = {"state": "ready" if ready else "attention", **details.to_dict()}
        except PrinterBusy:
            return {"state": "printing"}
        except NiimbotError as error:
            result = {"state": "unavailable", "error": describe_error(error)}
        self._status = (time.monotonic(), result)
        return result


# Requests


def _number(body: dict, name: str, default: int | None, low: int, high: int) -> int | None:
    value = body.get(name, default)
    if value is None and default is None:
        return None
    if isinstance(value, bool) or not isinstance(value, int) or not low <= value <= high:
        raise LabelError(f"'{name}' must be a whole number from {low} to {high}.")
    return value


def labels_from_request(body: Any) -> list[Label]:
    """Build filled-in labels from a preview or print request."""
    if not isinstance(body, dict):
        raise LabelError("The request must be a JSON object.")
    sources = [name for name in ("template", "label", "image") if body.get(name) is not None]
    if len(sources) != 1:
        raise LabelError("Give exactly one of 'template', 'label' or 'image'.")
    if sources == ["template"]:
        label = store.load_template(str(body["template"]))
    elif sources == ["label"]:
        label = Label.from_dict(body["label"])
    else:
        config = store.Config.load()
        width = body.get("width", config.width)
        height = body.get("height", config.height)
        picture = {"type": "image", "src": body["image"], "w": width, "h": height}
        if body.get("dither"):
            picture["mode"] = Picture.choices["mode"][1]
        label = Label.from_dict({"width": width, "height": height, "elements": [picture]})

    records = body.get("records")
    if records is None:
        records = [body.get("fields") or {}]
    elif body.get("fields") is not None:
        raise LabelError("Give either 'fields' or 'records', not both.")
    if not isinstance(records, list) or not records:
        raise LabelError("'records' must be a list with at least one entry.")
    if len(records) > MAX_PAGES:
        raise LabelError(f"A single job is limited to {MAX_PAGES} labels.")
    if not all(isinstance(record, dict) for record in records):
        raise LabelError("Field values must be given as a JSON object.")
    return [label.fill(record) for record in records]


def job_from_request(body: Any) -> Job:
    labels = labels_from_request(body)
    copies = _number(body, "copies", 1, 1, MAX_PAGES // len(labels))
    density = _number(body, "density", None, 1, 5) or labels[0].density
    images = [render(label) for label in labels]
    return Job(images, copies, density, LabelType[labels[0].label_type.upper()])


class HttpError(Exception):
    def __init__(self, status: int, code: str, message: str) -> None:
        super().__init__(message)
        self.status, self.code = status, code


class Agent(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, port: int, printer: str | None = None) -> None:
        super().__init__(("127.0.0.1", port), Handler)
        self.queue = PrintQueue(printer)
        port = self.server_address[1]
        self.local_hosts = {f"127.0.0.1:{port}", f"localhost:{port}"}


class Handler(BaseHTTPRequestHandler):
    server: Agent
    server_version = f"open-niimbot/{__version__}"
    sys_version = ""
    protocol_version = "HTTP/1.1"
    timeout = 60

    def log_message(self, format: str, *args: Any) -> None:
        pass

    def do_OPTIONS(self) -> None:
        # A preflight only asks what is possible. Unapproved sites get an answer
        # too, so that they can read the explanation in the refusal that follows.
        try:
            self._check_host()
        except HttpError as error:
            self._send_error(error)
            return
        self.send_response(204)
        self._cors_headers()
        self.send_header("Access-Control-Allow-Methods", "GET, POST")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.send_header("Access-Control-Max-Age", "600")
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self) -> None:
        self._respond(self._get)

    def do_POST(self) -> None:
        self._respond(self._post)

    def _respond(self, action) -> None:
        try:
            self._check_host()
            self._check_origin()
            action()
        except HttpError as error:
            self._send_error(error)
        except NiimbotError as error:
            status = 404 if error.code == "template_not_found" else 400
            self._send_error(HttpError(status, error.code, str(error)))
        except (ConnectionError, TimeoutError):
            self.close_connection = True
        except Exception as error:
            details = describe_error(error)
            self._send_error(HttpError(500, details["code"], details["message"]))

    # Access

    def _check_host(self) -> None:
        if self.headers.get("Host", "").lower() not in self.server.local_hosts:
            raise HttpError(403, "bad_host", "Use http://127.0.0.1 to reach the print agent.")

    def _check_origin(self) -> None:
        origin = self.headers.get("Origin")
        if origin is None:
            # Not a cross-origin script: a local program, or a page that embeds
            # this address as an image or link. Browsers label the latter.
            if self.headers.get("Sec-Fetch-Site", "none") not in ("none", "same-origin"):
                raise HttpError(403, "origin_not_allowed", "Websites must use fetch().")
            return
        if origin not in store.Config.load().allowed_origins:
            raise HttpError(
                403,
                "origin_not_allowed",
                f"{origin} may not print on this computer yet. "
                f"To allow it, run: open-niimbot web allow {origin}",
            )

    def _cors_headers(self) -> None:
        origin = self.headers.get("Origin")
        if origin:
            self.send_header("Access-Control-Allow-Origin", origin)
        self.send_header("Vary", "Origin")

    # Routes

    def _get(self) -> None:
        path = self.path.partition("?")[0]
        if path == "/v1/status":
            status = self.server.queue.printer_status()
            self._send_json({"version": __version__, "printer": status})
        elif path == "/v1/templates":
            self._send_json({"templates": _template_summaries()})
        elif path.startswith("/v1/jobs/"):
            job = self.server.queue.get(path.removeprefix("/v1/jobs/"))
            if not job:
                raise HttpError(404, "job_not_found", "There is no such print job.")
            self._send_json(job.to_dict())
        elif path == "/":
            self._send(200, "text/plain; charset=utf-8", b"The Open Niimbot agent is running.\n")
        else:
            raise HttpError(404, "not_found", "There is nothing at this address.")

    def _post(self) -> None:
        path = self.path.partition("?")[0]
        if path not in ("/v1/print", "/v1/preview"):
            raise HttpError(404, "not_found", "There is nothing at this address.")
        body = self._read_json()
        if path == "/v1/preview":
            self._send(200, "image/png", to_png(render(labels_from_request(body)[0])))
            return
        job = job_from_request(body)
        self.server.queue.add(job)
        self._send_json(job.to_dict(), 202)

    def _read_json(self) -> Any:
        # Insisting on this type makes browsers ask permission (a preflight)
        # before a page can send anything here.
        if self.headers.get_content_type() != "application/json":
            raise HttpError(415, "bad_request", "Send JSON with Content-Type: application/json.")
        try:
            length = int(self.headers.get("Content-Length", ""))
        except ValueError:
            raise HttpError(411, "bad_request", "Content-Length is required.") from None
        if not 0 <= length <= MAX_BODY:
            raise HttpError(413, "too_large", "The request is too large.")
        try:
            body = json.loads(self.rfile.read(length))
        except (ValueError, RecursionError):
            raise HttpError(400, "bad_request", "The request is not valid JSON.") from None
        return body

    # Responses

    def _send_error(self, error: HttpError) -> None:
        # An unread body would be mistaken for the next request.
        self.close_connection = True
        self._send_json({"error": {"code": error.code, "message": str(error)}}, error.status)

    def _send_json(self, value: Any, status: int = 200) -> None:
        self._send(status, "application/json", json.dumps(value).encode())

    def _send(self, status: int, content_type: str, body: bytes) -> None:
        self.send_response(status)
        self._cors_headers()
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)


def _template_summaries() -> list[dict]:
    summaries = []
    for name in store.list_templates():
        try:
            label = store.load_template(name)
        except LabelError:
            continue
        summaries.append(
            {
                "name": name,
                "width": label.width,
                "height": label.height,
                "fields": label.field_names(),
            }
        )
    return summaries


def serve(port: int, printer: str | None = None) -> None:
    try:
        agent = Agent(port, printer)
    except OSError as error:
        raise NiimbotError(
            f"Could not listen on port {port}: {error.strerror}. Is the agent already running?"
        ) from error
    print(f"Open Niimbot agent on http://127.0.0.1:{port} (Ctrl+C to stop)", flush=True)
    origins = store.Config.load().allowed_origins
    print(f"Websites that may print: {', '.join(origins) or 'none yet'}", flush=True)
    with agent:
        agent.serve_forever()
