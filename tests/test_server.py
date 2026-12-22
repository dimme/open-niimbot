import http.client
import json
import threading
import time
from pathlib import Path

import pytest

from open_niimbot import store
from open_niimbot.label import Label
from open_niimbot.server import Agent

SHOP = "https://shop.example.com"
ORDER = Label.from_json((Path(__file__).parent.parent / "examples/order.json").read_text("utf-8"))
FIELDS = {"order_id": 1, "customer": "Anna", "items": "Tea", "url": "u"}


class Client:
    def __init__(self, agent):
        self.port = agent.server_address[1]

    def __call__(self, method, path, body=None, headers=None, origin=SHOP):
        headers = dict(headers or {})
        if origin:
            headers["Origin"] = origin
        if body is not None:
            headers.setdefault("Content-Type", "application/json")
            body = body if isinstance(body, (bytes, str)) else json.dumps(body)
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        connection.request(method, path, body, headers)
        response = connection.getresponse()
        data = response.read()
        connection.close()
        if response.getheader("Content-Type") == "application/json":
            data = json.loads(data)
        return response, data

    def wait(self, job):
        deadline = time.monotonic() + 10
        while job["state"] not in ("done", "failed"):
            assert time.monotonic() < deadline
            time.sleep(0.02)
            job = self("GET", f"/v1/jobs/{job['id']}")[1]
        return job


@pytest.fixture
def printed(tmp_path):
    return tmp_path / "printed"


@pytest.fixture
def client(printed):
    store.Config(allowed_origins=[SHOP]).save()
    store.save_template("order", ORDER)
    with Agent(0, f"sim:{printed}") as agent:
        threading.Thread(target=agent.serve_forever, daemon=True).start()
        yield Client(agent)
        agent.shutdown()


def test_print_from_a_website(client, printed):
    response, job = client("POST", "/v1/print", {"template": "order", "fields": FIELDS})
    assert response.status == 202
    assert response.getheader("Access-Control-Allow-Origin") == SHOP
    job = client.wait(job)
    assert (job["state"], job["done"], job["total"]) == ("done", 1, 1)
    assert len(list(printed.iterdir())) == 1


def test_print_many(client, printed):
    body = {"template": "order", "records": [FIELDS, {**FIELDS, "order_id": 2}], "copies": 2}
    job = client.wait(client("POST", "/v1/print", body)[1])
    assert job["done"] == 4
    assert len(list(printed.iterdir())) == 2


def test_failed_job_is_explained_and_the_queue_goes_on(client, monkeypatch):
    from open_niimbot import server
    from open_niimbot.errors import PrinterOff

    real = server.open_printer

    def switched_off(*args, **kwargs):
        raise PrinterOff("The printer is switched off")

    body = {"template": "order", "fields": FIELDS}
    monkeypatch.setattr(server, "open_printer", switched_off)
    job = client.wait(client("POST", "/v1/print", body)[1])
    assert job["error"]["code"] == "printer_off"
    monkeypatch.setattr(server, "open_printer", real)
    assert client.wait(client("POST", "/v1/print", body)[1])["state"] == "done"


@pytest.mark.parametrize(
    "origin", ["https://evil.example", "http://shop.example.com", f"{SHOP}:8443", "null"]
)
def test_other_websites_are_refused(client, printed, origin):
    for method, path, body in [
        ("POST", "/v1/print", {"template": "order", "fields": FIELDS}),
        ("POST", "/v1/preview", {"template": "order", "fields": FIELDS}),
        ("GET", "/v1/status", None),
        ("GET", "/v1/templates", None),
    ]:
        response, data = client(method, path, body, origin=origin)
        assert response.status == 403
        assert data["error"]["code"] == "origin_not_allowed"
    assert not printed.exists()


def test_approval_takes_effect_at_once(client):
    assert client("GET", "/v1/templates", origin="https://new.example")[0].status == 403
    store.Config(allowed_origins=["https://new.example"]).save()
    assert client("GET", "/v1/templates", origin="https://new.example")[0].status == 200
    assert client("GET", "/v1/templates")[0].status == 403


def test_dns_rebinding_and_embedding_are_refused(client):
    response, data = client("GET", "/v1/status", headers={"Host": "evil.example"}, origin=None)
    assert (response.status, data["error"]["code"]) == (403, "bad_host")
    response, _ = client("GET", "/v1/status", headers={"Sec-Fetch-Site": "cross-site"}, origin=None)
    assert response.status == 403


def test_local_programs_need_no_origin(client):
    assert client("GET", "/v1/templates", origin=None)[0].status == 200


def test_preflight(client):
    response, _ = client("OPTIONS", "/v1/print")
    assert response.status == 204
    assert response.getheader("Access-Control-Allow-Origin") == SHOP
    assert "Content-Type" in response.getheader("Access-Control-Allow-Headers")


def test_status_and_templates(client):
    assert client("GET", "/v1/status")[1]["printer"]["state"] == "ready"
    (template,) = client("GET", "/v1/templates")[1]["templates"]
    assert template["fields"] == ["order_id", "customer", "items", "url"]


def test_preview(client, printed):
    response, data = client("POST", "/v1/preview", {"template": "order", "fields": FIELDS})
    assert response.getheader("Content-Type") == "image/png"
    assert data.startswith(b"\x89PNG")
    assert not printed.exists()


@pytest.mark.parametrize(
    "body, status, code",
    [
        ({}, 400, "invalid_label"),
        ([], 400, "invalid_label"),
        ({"template": "nope"}, 404, "template_not_found"),
        ({"template": "../config"}, 400, "invalid_label"),
        ({"template": "order"}, 400, "invalid_label"),
        ({"template": "order", "fields": FIELDS, "copies": 0}, 400, "invalid_label"),
        ({"template": "order", "fields": FIELDS, "copies": 501}, 400, "invalid_label"),
        ({"template": "order", "fields": FIELDS, "copies": True}, 400, "invalid_label"),
        ({"template": "order", "records": []}, 400, "invalid_label"),
        ({"template": "order", "records": ["x"]}, 400, "invalid_label"),
        ({"template": "order", "label": {}}, 400, "invalid_label"),
        ({"image": "file:///etc/passwd"}, 400, "invalid_label"),
        (b"{nope", 400, "bad_request"),
    ],
)
def test_bad_requests(client, printed, body, status, code):
    response, data = client("POST", "/v1/print", body)
    assert (response.status, data["error"]["code"]) == (status, code)
    assert not printed.exists()


def test_form_posts_are_refused(client):
    headers = {"Content-Type": "text/plain"}
    assert client("POST", "/v1/print", "{}", headers)[0].status == 415


def test_oversized_requests_are_refused(client):
    headers = {"Content-Length": str(11 * 1024 * 1024)}
    assert client("POST", "/v1/print", b"", headers)[0].status == 413
