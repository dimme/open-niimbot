# OpenNiimbot

Design and print labels on a Niimbot B1, over USB or Bluetooth, in two ways:

- **Command line**: `open-niimbot text "Hello"`
- **Desktop app**: draw a label, save it as a template, print it

Both share the same templates and the same renderer, so a label looks the same
everywhere, previews included.

## Install

You need Python 3.11 or newer and [pipx](https://pipx.pypa.io/stable/installation/).
In the folder of this project, on Linux and on Windows:

```sh
pipx install ".[gui]"          # leave out [gui] if you only want the command line
open-niimbot menu add          # put the app in the applications menu, or Start menu
open-niimbot config --size 50x30
open-niimbot status            # the printer must be switched on
```

If `open-niimbot` is not found, run `pipx ensurepath` and open a new terminal. To
update, run the first command again with `--force`. To uninstall, run
`open-niimbot menu remove` and then `pipx uninstall open-niimbot`.

Developed and tested on Linux. On Windows, only the parts that do not need a
printer have been tested, under Wine.

Optional on Linux: the udev rule in `packaging/`, for a faster start after plugging
in the USB cable, without joining the `dialout` group.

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

## Ready-made designs

More than 60 designs are included, for jars, spices, the freezer, letters and
parcels, keys, cables, drawers, moving boxes, binders, price tags, plants, paint
tins, tools and more. [See them all](docs/designs.png).

```sh
open-niimbot designs                           # list them, with their fields
open-niimbot designs cables --preview all.png  # see what they look like
open-niimbot print jar --set name=Flour --set note="Best before 08/2027"
open-niimbot print window-key --csv keys.csv   # a tag for every key in a list
```

For the last one, `keys.csv` has the fields on the first line and a key on each other:

```
room,window
Kitchen,Left window
Bedroom,Balcony door
```

In the app, choose *File > New from design*, change what you like, and save it as
a template of your own. A template with the same name as a design is used instead.

They fit 50x30 mm labels, except `parcel` and `binder-spine`, which are 50x80 mm.
`network-cable`, `power-cable`, `key-tag-folded`, `door-key` and `window-key` are
folded at the marks, around the cable or key ring. `spices` is two labels, to cut apart. In
`wifi`, write a backslash before any `\`, `;`, `,`, `"` or `:` in the name or
password.

## Desktop app

Start it from the menu or with `open-niimbot gui`. Click to add things, drag to
move, drag the blue corner to resize (hold Alt for fine steps). Write `{name}` in a
text, QR code or barcode to make a field that is filled in for each print. The pink
edges on 50 mm labels are outside the 48 mm print head and stay blank.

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
the drawing. `cli.py` and `gui/` sit on top. `designs/` has the ready-made designs:
to add one, export it from the app into a category folder. Then update the picture
with `open-niimbot designs --preview docs/designs.png`.

The protocol was worked out by the community. Thanks to
[niimbluelib](https://github.com/MultiMote/niimbluelib) and the
[niim.blue documentation](https://printers.niim.blue/).
