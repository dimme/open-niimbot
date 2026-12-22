<p align="center"><img src="assets/icon.svg" alt="The OpenNiimbot logo" width="128"></p>

# OpenNiimbot

Design and print labels on a Niimbot B1, over USB or Bluetooth, in two ways:

- **Command line**: `open-niimbot text "Hello"`
- **Desktop app**: draw a label, save it as a template, print it

Both share the same templates and the same renderer, so a label looks the same
everywhere, previews included.

## Install

Download the file for your system from the
[releases page](https://github.com/dimme/open-niimbot/releases) and unpack it. There
is usually nothing else to install. It holds two programs, `open-niimbot` for the command
line and `open-niimbot-gui` for the app. Keep them together in one folder.

**Linux** (64-bit PC). Put them where the terminal finds them, and add the app to the
applications menu:

```sh
install -D -t ~/.local/bin open-niimbot open-niimbot-gui
~/.local/bin/open-niimbot menu add
```

This also shows the logo on the programs in GNOME Files, as Linux programs cannot hold
one themselves. If the terminal cannot find `open-niimbot` after that, log out and in again. For a
printer on USB, copy `70-niimbot.rules` to `/etc/udev/rules.d/` and plug the cable in
again, or join the `dialout` group.

The command line runs on any distribution. The app needs glibc 2.28 or newer, such as
in Debian 11, Ubuntu 20.04 and Fedora, but not Alpine, and the graphics libraries that
desktops have. If its window does not open, install what is missing:

```sh
# Debian and Ubuntu
sudo apt install libx11-6 libxcursor1 libxi6 libx11-xcb1 libxkbcommon-x11-0 libgl1 libegl1 libwayland-egl1
# Fedora
sudo dnf install libX11 libXcursor libXi libX11-xcb libxkbcommon-x11 libglvnd-egl libwayland-egl
```

**Windows** (64-bit). Move the folder to where it can stay, open `open-niimbot-gui.exe`
and choose *File > Add to applications menu* to get it in the Start menu. Windows may
warn that it does not know the program: choose *More info > Run anyway*.

**macOS** 11 or newer. There is no download, but you can build it yourself. Install
[Rust](https://rustup.rs), then run this in a copy of this project:

```sh
cargo install --path .
open-niimbot gui
```

macOS asks for permission to use Bluetooth, in the name of your terminal.

To uninstall, run `open-niimbot menu remove` and delete the programs. Settings and
templates are in the folder that `open-niimbot config` shows.

Developed and tested on Linux with a real printer. The Windows programs have only been
tested without a printer. On macOS only the automatic tests have run.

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
- Labels look the same on every computer: *sans*, *serif* and *monospace* are fonts
  that come with the programs. Fonts of your computer can be used too.
- Text uses one font at a time. For names in, say, Chinese or Arabic script,
  choose a font that has those characters.

## Development

You need [Rust](https://rustup.rs) and, on Linux, a C compiler.

```sh
cargo run -- status                         # the command line
cargo run --bin open-niimbot-gui            # the app
cargo test                                  # uses a simulated printer, never real labels
cargo install --path .                      # install both programs
```

`protocol.rs` has the wire format, `printer.rs` the print sequence, `serial.rs` and
`bluetooth.rs` the connections, `label.rs` the label model, `render.rs` the drawing.
`cli.rs` and `gui/` sit on top. `assets/designs/` has the ready-made designs: to add
one, export it from the app into a category folder. Then update the picture with
`cargo run -- designs --preview docs/designs.png`.

To make a release, set the version in `Cargo.toml`, commit, and push a tag with the
same number:

```sh
git tag v0.2.1
git push origin main v0.2.1
```

GitHub then builds and tests the programs for Linux and Windows and puts them on the
releases page.

The protocol was worked out by the community. Thanks to
[niimbluelib](https://github.com/MultiMote/niimbluelib) and the
[niim.blue documentation](https://printers.niim.blue/).

## License

[MIT with the Commons Clause](LICENSE). In short:

- Use it for free, also at work, and print as many labels as you like, also to sell.
- Change it and share your version for free, with the license included.
- To sell it, or a product or service that is mainly based on it, you need an
  agreement first. [Open an issue](https://github.com/dimme/open-niimbot/issues) to
  ask for one.

The built-in Noto fonts have [their own license](assets/fonts/OFL.txt), and so do the
libraries, which are listed in the downloads.
