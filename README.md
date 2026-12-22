# OpenNiimbot

Design and print labels on a Niimbot B1 over USB, in three ways:

- **Command line**: `open-niimbot text "Hello"`
- **Desktop app**: draw a label, save it as a template, print it
- **Websites**: a web shop you visit prints on the printer attached to your PC

All three share the same templates and the same renderer, so a label looks the
same everywhere, previews included.

## Install

Needs Python 3.11 or newer. Developed and tested on Linux.

```sh
pipx install '.[gui]'          # leave out [gui] if you only want the command line
open-niimbot status            # the printer must be switched on
open-niimbot config --size 50x30
```

Optional, in `packaging/`: a udev rule (faster start after plugging in, no
`dialout` group needed) and a menu entry
(`cp packaging/open-niimbot.desktop ~/.local/share/applications/`).

## Command line

```sh
open-niimbot text "Fragile\nThis side up" --bold
open-niimbot qr https://example.com --caption "Scan me"
open-niimbot barcode 590123412345 --format ean13
open-niimbot image photo.jpg --dither

open-niimbot templates import examples/order.json
open-niimbot print order --set order_id=10042 --set customer="Anna" --set items="Tea" --set url=https://example.com
open-niimbot print order --csv orders.csv      # one label per row
```

Try things without using up labels:

- `--preview label.png` saves a picture and does not touch the printer.
- `--printer sim:FOLDER` runs the whole job against a simulated printer that
  writes PNG files. This works for `serve` too.

## Desktop app

`open-niimbot gui`. Click to add things, drag to move, drag the blue corner to
resize (hold Alt for fine steps). Write `{name}` in a text, QR code or barcode to
make a field that is filled in for each print. The pink edges on 50 mm labels are
outside the 48 mm print head and stay blank.

## Printing from a website

Browsers do not let websites use printers directly. Instead, a small agent runs
on the PC with the printer, and the website's JavaScript talks to it.

```
your website (any server)  ->  browser on your PC  ->  agent on 127.0.0.1  ->  B1
```

The server needs no connection to your PC.

**Once, on the PC with the printer:**

```sh
open-niimbot web allow https://shop.example.com   # the site that may print
open-niimbot service install                      # run the agent at every login
```

To undo these: `open-niimbot service uninstall` and `open-niimbot web deny ADDRESS`.
Uninstall the service before removing OpenNiimbot itself.

Or use the *Websites* menu in the app. To run the agent in a terminal instead:
`open-niimbot serve`.

**In the website**, copy `web/open-niimbot.js` (plain JavaScript, no
dependencies, types included) and call it from a button:

```js
import { OpenNiimbot } from "./open-niimbot.js";

const printer = new OpenNiimbot();

await printer.print({
  template: "order",               // designed and saved in the app
  fields: { order_id: 10042, customer: "Anna", items: "Tea", url: "https://..." },
  copies: 1,
});
```

`print` resolves when the labels are out, and throws a `NiimbotError` with a
readable `message` and a stable `code` otherwise. Several labels in one job:
`records: [{...}, {...}]` instead of `fields`. Also available: `status()`,
`templates()` and `preview(request)`, which returns a PNG.

The first time, Chrome, Edge and Firefox ask whether the site may reach apps on
this device. Choose Allow. The site must use HTTPS, except on `localhost`.

To see it work, with the `order` template imported:

```sh
open-niimbot web allow http://localhost:8000
open-niimbot serve --printer sim:printed &     # leave out --printer to use labels
python3 -m http.server 8000 --directory web    # open http://localhost:8000/demo.html
```

### Error codes

| Code | Meaning |
| --- | --- |
| `agent_unreachable` | The agent is not running on this computer |
| `browser_blocked` | The browser permission was refused |
| `origin_not_allowed` | The site is not approved, the message has the command |
| `printer_not_found`, `printer_off`, `printer_busy` | As they say |
| `printer_fault` | Lid open, no labels, overheated and so on |
| `communication_error` | The printer stopped answering |
| `template_not_found`, `invalid_label` | The request needs fixing |

### HTTP API

| Request | Answer |
| --- | --- |
| `GET /v1/status` | Printer state, battery, labels left |
| `GET /v1/templates` | Saved templates and their fields |
| `POST /v1/preview` | A PNG |
| `POST /v1/print` | `202` and a job |
| `GET /v1/jobs/ID` | Progress: `queued`, `printing`, `done` or `failed` |

A request names one of `template`, `label` (label JSON, see `examples/`) or
`image` (a data URI), plus `fields` or `records`, `copies` and `density`.

### Security

The agent listens on `127.0.0.1` only and answers only the websites you approved,
going by the `Origin` header that browsers set and pages cannot forge. Programs
already running on your PC can print too. An approved site can print anything
and see your template names and printer serial number, so approve only sites you
trust.

## Good to know

- A B1 that is switched off still shows up on USB because it is charging.
  OpenNiimbot detects this and says so.
- The app, the command line and the agent can all be open at once. The printer
  is only held during a job, and others wait their turn.
- A missing field is an error, never a half-empty label. Pass an empty value to
  leave something blank on purpose.
- Text uses one font at a time. For names in, say, Chinese or Arabic script,
  choose a font that has those characters.

## Development

```sh
python3 -m venv .venv && .venv/bin/pip install -e '.[gui,test]'
.venv/bin/pytest -n auto       # uses a simulated printer, never real labels
```

`protocol.py` has the wire format, `printer.py` the print sequence, `label.py` the
label model, `render.py` the drawing. `cli.py`, `gui/` and `server.py` sit on top.

The protocol was worked out by the community. Thanks to
[niimbluelib](https://github.com/MultiMote/niimbluelib) and the
[niim.blue documentation](https://printers.niim.blue/).
