"""The open-niimbot command."""

from __future__ import annotations

import argparse
import csv
import importlib.util
import json
import sys
from pathlib import Path

from . import __version__, gallery, menu, store
from .errors import BluetoothUnavailable, LabelError, NiimbotError
from .label import QR, Barcode, Label, Picture, Text, encode_data_uri
from .printer import find_ports, open_printer
from .protocol import LabelType
from .render import render, to_png

IMAGE_KINDS = {".png": "png", ".jpg": "jpeg", ".jpeg": "jpeg", ".gif": "gif", ".bmp": "bmp",
               ".webp": "webp"}  # fmt: skip
MARGIN = 2.0  # mm kept clear around quick labels


def main(argv: list[str] | None = None) -> int:
    arguments = build_parser().parse_args(argv)
    try:
        return arguments.run(arguments) or 0
    except NiimbotError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1
    except BrokenPipeError:
        return 1
    except OSError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("\nStopped.", file=sys.stderr)
        return 130


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="open-niimbot", description="Print labels on a Niimbot B1."
    )
    parser.add_argument("--version", action="version", version=__version__)
    commands = parser.add_subparsers(title="commands", metavar="COMMAND", required=True)

    device = argparse.ArgumentParser(add_help=False)
    device.add_argument(
        "--printer", metavar="PRINTER",
        help="serial port, bt:NAME for Bluetooth, or sim:FOLDER to write PNG files instead",
    )  # fmt: skip
    output = argparse.ArgumentParser(add_help=False, parents=[device])
    output.add_argument("-n", "--copies", type=int, default=1, help="copies of each label")
    output.add_argument("--density", type=int, choices=range(1, 6), help="darkness, default 3")
    output.add_argument("--preview", metavar="FILE", help="save a PNG here instead of printing")
    size = argparse.ArgumentParser(add_help=False)
    size.add_argument("--size", type=_size, metavar="WxH", help="label size in mm, like 50x30")

    def add(name: str, function, help_text: str, parents=(), to=commands):
        command = to.add_parser(name, help=help_text, description=help_text, parents=parents)
        command.set_defaults(run=function)
        return command

    command = add("status", _status, "Show the printer, battery and label roll.", [device])
    command.add_argument("--json", action="store_true", help="machine readable output")

    add("printers", _printers, "List the printers on USB and in Bluetooth range.")

    command = add("text", _text, "Print a text label.", [output, size])
    command.add_argument("text", help=r"the text, \n starts a new line")
    command.add_argument("--font", default="sans", help="font family, default sans")
    command.add_argument("--points", type=float, default=60, help="largest size to use")
    command.add_argument("--bold", action="store_true")
    command.add_argument("--align", choices=("left", "center", "right"), default="center")

    command = add("qr", _qr, "Print a QR code, with an optional caption.", [output, size])
    command.add_argument("data")
    command.add_argument("--caption", help="text next to the code")

    command = add("barcode", _barcode, "Print a barcode.", [output, size])
    command.add_argument("data")
    command.add_argument("--format", choices=Barcode.choices["format"], default="code128")

    command = add("image", _image, "Print a picture.", [output, size])
    command.add_argument("file", type=Path)
    command.add_argument("--dither", action="store_true", help="simulate grey, for photos")

    command = add("print", _print, "Print a template, a ready-made design or a label file.", [output])
    command.add_argument("template", help="template or design name, or path to a .json label")
    command.add_argument(
        "--set", action="append", default=[], metavar="FIELD=VALUE", help="fill in a field"
    )
    command.add_argument("--csv", metavar="FILE", help="print one label per row, - for stdin")

    command = add("designs", _designs, "List the ready-made designs and their fields.")
    command.add_argument("category", nargs="?", choices=list(gallery.categories()))
    command.add_argument("--preview", metavar="FILE", help="save a picture of them as PNG")

    templates = commands.add_parser("templates", help="Manage saved templates.")
    group = templates.add_subparsers(metavar="ACTION", required=True)
    add("list", _templates_list, "List the templates and their fields.", to=group)
    command = add("export", _templates_export, "Write a template as JSON.", to=group)
    command.add_argument("name")
    command = add("import", _templates_import, "Save a label file as a template.", to=group)
    command.add_argument("file", type=Path)
    command.add_argument("--name", help="default: the file name")
    command.add_argument("--force", action="store_true", help="replace an existing template")
    command = add("delete", _templates_delete, "Delete a template.", to=group)
    command.add_argument("name")

    command = add("config", _config, "Show or change the defaults.")
    command.add_argument("--size", type=_size, metavar="WxH", help="default label size in mm")
    command.add_argument("--printer", help="serial port, bt:NAME, or 'auto'")

    add("gui", _gui, "Open the label designer.")
    applications = commands.add_parser("menu", help="Put the app in the applications menu.")
    group = applications.add_subparsers(metavar="ACTION", required=True)
    add("add", _menu_add, "Add the app to the applications menu, or Start menu.", to=group)
    add("remove", _menu_remove, "Remove the app from the menu.", to=group)
    return parser


def _size(text: str) -> tuple[float, float]:
    try:
        width, height = (float(part) for part in text.lower().split("x"))
    except ValueError:
        raise argparse.ArgumentTypeError("use WIDTHxHEIGHT in mm, for example 50x30") from None
    return width, height


# Printing


def _output(arguments, labels: list[Label]) -> None:
    """Preview or print labels whose fields are filled in."""
    images = [render(label) for label in labels]
    if arguments.preview:
        path = Path(arguments.preview)
        for number, image in enumerate(images, 1):
            target = path if len(images) == 1 else path.with_stem(f"{path.stem}-{number}")
            target.write_bytes(to_png(image))
            print(f"Saved {target}")
        return

    def progress(done: int, total: int) -> None:
        if sys.stderr.isatty():
            print(f"\rPrinted {done} of {total}", end="", file=sys.stderr, flush=True)

    port = arguments.printer or store.Config.load().printer
    with open_printer(port) as printer:
        printer.print_pages(
            images,
            copies=arguments.copies,
            density=arguments.density or labels[0].density,
            label_type=LabelType[labels[0].label_type.upper()],
            progress=progress,
        )
    if sys.stderr.isatty():
        print(file=sys.stderr)
    total = len(images) * arguments.copies
    print(f"Printed {total} label{'s' if total != 1 else ''}.")


def _quick_label(arguments) -> Label:
    config = store.Config.load()
    width, height = arguments.size or (config.width, config.height)
    label = Label(width=width, height=height)
    label.validate()
    return label


def _finish_quick(arguments, label: Label) -> None:
    label.validate()
    _output(arguments, [label])


def _text(arguments) -> None:
    label = _quick_label(arguments)
    label.elements.append(
        Text(
            MARGIN, MARGIN, label.width - 2 * MARGIN, label.height - 2 * MARGIN,
            text=arguments.text.replace("\\n", "\n"), font=arguments.font, size=arguments.points,
            bold=arguments.bold, align=arguments.align, valign="middle",
        )
    )  # fmt: skip
    _finish_quick(arguments, label)


def _qr(arguments) -> None:
    label = _quick_label(arguments)
    side = min(label.width, label.height) - 2 * MARGIN
    if arguments.caption:
        if label.width > label.height:
            code = QR(MARGIN, MARGIN, side, side, data=arguments.data)
            left = side + 2 * MARGIN
            caption = Text(left, MARGIN, label.width - left - MARGIN, side, valign="middle")
        else:
            side = min(side, label.height * 0.7)
            code = QR((label.width - side) / 2, MARGIN, side, side, data=arguments.data)
            top = side + 2 * MARGIN
            caption = Text(
                MARGIN, top, label.width - 2 * MARGIN, label.height - top - MARGIN, align="center"
            )
        caption.text, caption.size = arguments.caption, 24
        label.elements += [code, caption]
    else:
        x, y = (label.width - side) / 2, (label.height - side) / 2
        label.elements.append(QR(x, y, side, side, data=arguments.data))
    _finish_quick(arguments, label)


def _barcode(arguments) -> None:
    label = _quick_label(arguments)
    label.elements.append(
        Barcode(
            MARGIN, MARGIN, label.width - 2 * MARGIN, label.height - 2 * MARGIN,
            data=arguments.data, format=arguments.format,
        )
    )  # fmt: skip
    _finish_quick(arguments, label)


def _image(arguments) -> None:
    label = _quick_label(arguments)
    kind = IMAGE_KINDS.get(arguments.file.suffix.lower())
    if not kind:
        raise LabelError(f"Unsupported picture type. Use {', '.join(IMAGE_KINDS)}.")
    label.elements.append(
        Picture(
            0, 0, label.width, label.height,
            src=encode_data_uri(arguments.file.read_bytes(), kind),
            mode="dither" if arguments.dither else "threshold",
        )
    )  # fmt: skip
    _finish_quick(arguments, label)


def _print(arguments) -> None:
    if arguments.template.endswith(".json"):
        label = Label.from_json(Path(arguments.template).read_text("utf-8"))
    else:
        label = store.load_template(arguments.template)
    values = {}
    for assignment in arguments.set:
        name, separator, value = assignment.partition("=")
        if not separator:
            raise LabelError(f"--set needs FIELD=VALUE, got {assignment!r}.")
        values[name] = value
    records = _read_csv(arguments.csv) if arguments.csv else [{}]
    _output(arguments, [label.fill({**values, **record}) for record in records])


def _read_csv(path: str) -> list[dict]:
    if path == "-":
        rows = list(csv.DictReader(sys.stdin))
    else:
        with open(path, newline="", encoding="utf-8-sig") as file:
            rows = list(csv.DictReader(file))
    if not rows:
        raise LabelError("The CSV file has no rows. The first line must name the fields.")
    return rows


# Everything else


def _printers(arguments) -> None:
    from . import bluetooth

    ports = find_ports()
    for port in ports:
        print(f"{port}  (USB)")
    try:
        names = bluetooth.find_names()
    except BluetoothUnavailable as error:
        names = []
        print(error, file=sys.stderr)
    for name in names:
        print(f"bt:{name}  (Bluetooth)")
    if not ports and not names:
        print("No printers found. A printer that is connected to a phone does not show up.")


def _status(arguments) -> None:
    port = arguments.printer or store.Config.load().printer
    with open_printer(port) as printer:
        status = printer.status()
    if arguments.json:
        print(json.dumps(status.to_dict(), indent=2))
        return

    def words(value: bool | None, yes: str, no: str) -> str:
        return "unknown" if value is None else yes if value else no

    print(f"Printer   Niimbot {status.model}, serial {status.serial}")
    print(f"Port      {status.port}")
    print(f"Firmware  {status.firmware} (hardware {status.hardware})")
    print(f"Battery   {status.battery}%" if status.battery is not None else "Battery   unknown")
    print(f"Lid       {words(status.lid_closed, 'closed', 'open')}")
    print(f"Labels    {words(status.labels_loaded, 'loaded', 'missing')}")
    if status.roll_total is not None:
        print(f"Roll      {status.roll_used} of {status.roll_total} used")


def _designs(arguments) -> None:
    categories = gallery.categories()
    if arguments.category:
        categories = {arguments.category: categories[arguments.category]}
    if arguments.preview:
        names = [name for group in categories.values() for name in group]
        Path(arguments.preview).write_bytes(to_png(gallery.overview(names)))
        print(f"Saved {arguments.preview}")
        return
    for category, names in categories.items():
        print(category.capitalize())
        for name in names:
            _describe(f"  {name}", gallery.load(name))


def _describe(name: str, label: Label) -> None:
    found = ", ".join(label.field_names()) or "none"
    print(f"{name}  {label.width:g}x{label.height:g} mm  fields: {found}")


def _templates_list(arguments) -> None:
    names = store.list_templates()
    if not names:
        print("No templates yet. Create one with 'open-niimbot gui' or 'templates import', "
              "or see 'open-niimbot designs'.")  # fmt: skip
    for name in names:
        try:
            label = store.load_template(name)
        except LabelError as error:
            print(f"{name}  (damaged: {error})")
            continue
        _describe(name, label)


def _templates_export(arguments) -> None:
    sys.stdout.write(store.load_template(arguments.name).to_json())


def _templates_import(arguments) -> None:
    label = Label.from_json(arguments.file.read_text("utf-8"))
    name = arguments.name or arguments.file.stem
    if store.template_path(name).exists() and not arguments.force:
        raise LabelError(f"There already is a template named {name!r}. Use --force to replace it.")
    print(f"Saved {store.save_template(name, label)}")


def _templates_delete(arguments) -> None:
    store.delete_template(arguments.name)
    print(f"Deleted {arguments.name}.")


def _config(arguments) -> None:
    config = store.Config.load()
    if arguments.size:
        config.width, config.height = arguments.size
        Label(width=config.width, height=config.height).validate()
    if arguments.printer:
        config.printer = None if arguments.printer == "auto" else arguments.printer
    if arguments.size or arguments.printer:
        config.save()
    print(f"Label size  {config.width:g}x{config.height:g} mm")
    print(f"Printer     {config.printer or 'auto'}")
    print(f"Files       {store.config_dir()}")


def _menu_add(arguments) -> None:
    if not importlib.util.find_spec("PySide6"):
        raise NiimbotError("The app needs PySide6. Install again with the [gui] extra.")
    print(f"Added {menu.add()}")


def _menu_remove(arguments) -> None:
    print("Removed the app from the menu." if menu.remove() else "The app was not in the menu.")


def _gui(arguments) -> int:
    try:
        from .gui.app import main as gui_main
    except ImportError as error:
        raise NiimbotError(
            f"The app needs PySide6 ({error}). Install again with the [gui] extra, see README.md."
        ) from error
    return gui_main()
