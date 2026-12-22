# OpenNiimbot

Design and print labels on a Niimbot B1, over USB or Bluetooth, in two ways:

- **Command line**: `open-niimbot text "Hello"`
- **Desktop app**: draw a label, save it as a template, print it

Both share the same templates and the same renderer, so a label looks the same
everywhere, previews included.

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
  writes PNG files.

## Desktop app

`open-niimbot gui`. Click to add things, drag to move, drag the blue corner to
resize (hold Alt for fine steps). Write `{name}` in a text, QR code or barcode to
make a field that is filled in for each print. The pink edges on 50 mm labels are
outside the 48 mm print head and stay blank.

## USB or Bluetooth

Without further settings, the printer on the USB cable is used, or else the one
in Bluetooth range. Bluetooth needs no pairing, only a printer that is switched on.

```sh
open-niimbot printers                          # list what is connected or in range
open-niimbot status --printer bt:B1-A123456789 # use one printer, once
open-niimbot config --printer bt:B1-A123456789 # use it from now on
open-niimbot config --printer auto             # back to the default
```

`--printer` takes a serial port such as `/dev/ttyACM0`, `bt:` with a name or
address, or `bt` for the only printer in Bluetooth range. In the app, use
*Printer > Choose printer*.

If other people nearby have a B1 too, choose yours by name. Otherwise a label may
come out of theirs when yours is switched off. Choosing by name is also a little
faster, since the search stops as soon as the printer is found.

## Good to know

- A B1 that is switched off still shows up on USB because it is charging.
  OpenNiimbot detects this and says so.
- The app and the command line can be open at once. The printer is only held
  during a job, and others wait their turn.
- Over Bluetooth the printer talks to one device at a time. While the Niimbot
  phone app is connected to it, OpenNiimbot cannot find it.
- The app refreshes the printer status by itself over USB only. Over Bluetooth
  this would keep the printer from switching itself off, so the status is read
  at startup, after printing and with *Printer > Check printer now*.
- A missing field is an error, never a half-empty label. Pass an empty value to
  leave something blank on purpose.
- Text uses one font at a time. For names in, say, Chinese or Arabic script,
  choose a font that has those characters.

## Development

```sh
python3 -m venv .venv && .venv/bin/pip install -e '.[gui,test]'
.venv/bin/pytest -n auto       # uses a simulated printer, never real labels
```

`protocol.py` has the wire format, `printer.py` the print sequence and USB,
`bluetooth.py` the Bluetooth connection, `label.py` the label model, `render.py`
the drawing. `cli.py` and `gui/` sit on top.

The protocol was worked out by the community. Thanks to
[niimbluelib](https://github.com/MultiMote/niimbluelib) and the
[niim.blue documentation](https://printers.niim.blue/).
