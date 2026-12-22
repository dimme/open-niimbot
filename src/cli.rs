//! The open-niimbot command.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::builder::PossibleValuesParser;
use clap::{Args, Parser, Subcommand};

use crate::error::Kind as ErrorKind;
use crate::label::{
    Align, Barcode, BarcodeFormat, Element, Fields, Kind, Label, Picture, Qr, Shading, Text,
    Valign, encode_data_uri,
};
use crate::printer::{Job, LOCK_TIMEOUT, open_printer, request_stop};
use crate::render::{Bitmap, render};
use crate::store::Config;
use crate::{Error, Result, bluetooth, gallery, menu, serial, store};

/// In mm, kept clear around quick labels.
const MARGIN: f64 = 2.0;

pub const IMAGE_KINDS: [(&str, &str); 6] = [
    ("png", "png"),
    ("jpg", "jpeg"),
    ("jpeg", "jpeg"),
    ("gif", "gif"),
    ("bmp", "bmp"),
    ("webp", "webp"),
];

/// Print a line. Ends the program quietly when nobody reads the output any more.
macro_rules! say {
    ($($argument:tt)*) => {
        say_text(&format!("{}\n", format_args!($($argument)*)))
    };
}

fn say_text(text: &str) {
    let mut output = std::io::stdout().lock();
    if output.write_all(text.as_bytes()).and_then(|()| output.flush()).is_err() {
        std::process::exit(1);
    }
}

/// Print labels on a Niimbot B1.
#[derive(Parser)]
#[command(name = "open-niimbot", version, disable_help_subcommand = true)]
#[command(args_override_self = true, infer_long_args = true)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Device {
    /// Serial port, bt:NAME for Bluetooth, or sim:FOLDER to write PNG files instead
    #[arg(long)]
    printer: Option<String>,
}

impl Device {
    fn choice(&self) -> Result<Option<String>> {
        match given(self.printer.clone()) {
            None => Ok(Config::load()?.printer),
            printer => Ok(printer),
        }
    }
}

/// Scripts pass on empty variables, which means the same as leaving the option out.
fn given(option: Option<String>) -> Option<String> {
    option.filter(|text| !text.is_empty())
}

#[derive(Args)]
struct Output {
    #[command(flatten)]
    device: Device,
    /// Copies of each label
    #[arg(short = 'n', long, value_name = "NUMBER", default_value_t = 1)]
    copies: usize,
    /// Darkness from 1 to 5, default 3
    #[arg(long, value_name = "NUMBER", value_parser = clap::value_parser!(i64).range(1..=5))]
    density: Option<i64>,
    /// Save a PNG here instead of printing
    #[arg(long, value_name = "FILE")]
    preview: Option<PathBuf>,
}

#[derive(Args)]
struct Quick {
    #[command(flatten)]
    output: Output,
    /// Label size in mm, like 50x30
    #[arg(long, value_name = "WxH", value_parser = parse_size)]
    size: Option<(f64, f64)>,
}

#[derive(Subcommand)]
enum Command {
    /// Show the printer, battery and label roll
    Status {
        #[command(flatten)]
        device: Device,
        /// Machine readable output
        #[arg(long)]
        json: bool,
    },
    /// List the printers on USB and in Bluetooth range
    Printers,
    /// Print a text label
    #[command(allow_negative_numbers = true)]
    Text {
        #[command(flatten)]
        quick: Quick,
        /// The text, \n starts a new line
        text: String,
        /// Font family
        #[arg(long, default_value = "sans")]
        font: String,
        /// Largest size to use
        #[arg(long, default_value_t = 60.0)]
        points: f64,
        #[arg(long)]
        bold: bool,
        #[arg(long, default_value = "center", value_parser = choices(Align::ALL, Align::as_str))]
        align: String,
    },
    /// Print a QR code, with an optional caption
    #[command(allow_negative_numbers = true)]
    Qr {
        #[command(flatten)]
        quick: Quick,
        data: String,
        /// Text next to the code
        #[arg(long, value_name = "TEXT")]
        caption: Option<String>,
    },
    /// Print a barcode
    #[command(allow_negative_numbers = true)]
    Barcode {
        #[command(flatten)]
        quick: Quick,
        data: String,
        #[arg(
            long,
            default_value = "code128",
            value_parser = choices(BarcodeFormat::ALL, BarcodeFormat::as_str)
        )]
        format: String,
    },
    /// Print a picture
    Image {
        #[command(flatten)]
        quick: Quick,
        file: PathBuf,
        /// Simulate grey, for photos
        #[arg(long)]
        dither: bool,
    },
    /// Print a template, a ready-made design or a label file
    Print {
        #[command(flatten)]
        output: Output,
        /// Template or design name, or path to a .json label
        template: String,
        /// Fill in a field
        #[arg(long, value_name = "FIELD=VALUE")]
        set: Vec<String>,
        /// Print one label per row, - for stdin
        #[arg(long, value_name = "FILE")]
        csv: Option<String>,
    },
    /// List the ready-made designs and their fields
    Designs {
        #[arg(value_parser = categories())]
        category: Option<String>,
        /// Save a picture of them as PNG
        #[arg(long, value_name = "FILE")]
        preview: Option<PathBuf>,
    },
    /// Manage saved templates
    #[command(subcommand)]
    Templates(Templates),
    /// Show or change the defaults
    Config {
        /// Default label size in mm
        #[arg(long, value_name = "WxH", value_parser = parse_size)]
        size: Option<(f64, f64)>,
        /// Serial port, bt:NAME, or 'auto'
        #[arg(long)]
        printer: Option<String>,
    },
    /// Open the label designer
    Gui,
    /// Put the app in the applications menu
    #[command(subcommand)]
    Menu(Menu),
}

#[derive(Subcommand)]
enum Templates {
    /// List the templates and their fields
    List,
    /// Write a template as JSON
    Export { name: String },
    /// Save a label file as a template
    Import {
        file: PathBuf,
        /// Default: the file name
        #[arg(long)]
        name: Option<String>,
        /// Replace an existing template
        #[arg(long)]
        force: bool,
    },
    /// Delete a template
    Delete { name: String },
}

#[derive(Subcommand)]
enum Menu {
    /// Add the app to the applications menu, or Start menu
    Add,
    /// Remove the app from the menu
    Remove,
}

fn choices<T: Copy>(all: &[T], text: impl Fn(T) -> &'static str) -> PossibleValuesParser {
    PossibleValuesParser::new(all.iter().map(|choice| text(*choice)).collect::<Vec<_>>())
}

fn categories() -> PossibleValuesParser {
    PossibleValuesParser::new(gallery::categories().iter().map(|c| c.name).collect::<Vec<_>>())
}

fn parse_size(text: &str) -> std::result::Result<(f64, f64), String> {
    let lower = text.to_lowercase();
    lower
        .split_once('x')
        .and_then(|(width, height)| Some((width.trim().parse().ok()?, height.trim().parse().ok()?)))
        .ok_or_else(|| "use WIDTHxHEIGHT in mm, for example 50x30".into())
}

/// Whether the printer is in use, which has to end properly.
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn main() -> ExitCode {
    // Without the handler, Ctrl-C still works but may leave a job half done.
    let _ = ctrlc::set_handler(|| {
        if BUSY.swap(false, Ordering::Relaxed) {
            request_stop();
        } else {
            eprintln!("\nStopped.");
            std::process::exit(130);
        }
    });
    match run(Arguments::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind == ErrorKind::Stopped => {
            eprintln!("\nStopped.");
            ExitCode::from(130)
        }
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Status { device, json } => status(device, json),
        Command::Printers => printers(),
        Command::Text { quick, text, font, points, bold, align } => {
            let mut label = quick_label(&quick)?;
            let text = Text {
                text: text.replace("\\n", "\n"),
                font,
                size: points,
                bold,
                align: Align::parse(&align).unwrap_or_default(),
                valign: Valign::Middle,
                ..Text::default()
            };
            let (width, height) = (label.width - 2.0 * MARGIN, label.height - 2.0 * MARGIN);
            label.elements.push(Element::new(MARGIN, MARGIN, width, height, Kind::Text(text)));
            finish_quick(&quick, &label)
        }
        Command::Qr { quick, data, caption } => {
            let mut label = quick_label(&quick)?;
            label.elements = qr_elements(&label, data, given(caption));
            finish_quick(&quick, &label)
        }
        Command::Barcode { quick, data, format } => {
            let mut label = quick_label(&quick)?;
            let format = BarcodeFormat::parse(&format).unwrap_or_default();
            let kind = Kind::Barcode(Barcode { data, format, ..Barcode::default() });
            let (width, height) = (label.width - 2.0 * MARGIN, label.height - 2.0 * MARGIN);
            label.elements.push(Element::new(MARGIN, MARGIN, width, height, kind));
            finish_quick(&quick, &label)
        }
        Command::Image { quick, file, dither } => {
            let mut label = quick_label(&quick)?;
            let mode = if dither { Shading::Dither } else { Shading::Threshold };
            let kind =
                Kind::Picture(Picture { src: load_image(&file)?, mode, ..Picture::default() });
            label.elements.push(Element::new(0.0, 0.0, label.width, label.height, kind));
            finish_quick(&quick, &label)
        }
        Command::Print { output, template, set, csv } => {
            let labels = fill_labels(&template, &set, given(csv).as_deref())?;
            print_labels(&output, &labels)
        }
        Command::Designs { category, preview } => designs(category.as_deref(), preview),
        Command::Templates(command) => templates(command),
        Command::Config { size, printer } => config(size, given(printer)),
        Command::Gui => open_app(),
        Command::Menu(Menu::Add) => {
            say!("Added {}", menu::add(&menu::program()?)?.display());
            Ok(())
        }
        Command::Menu(Menu::Remove) => {
            let found = menu::remove()?;
            say!(
                "{}",
                if found {
                    "Removed the app from the menu."
                } else {
                    "The app was not in the menu."
                }
            );
            Ok(())
        }
    }
}

// Printing

/// Preview or print labels whose fields are filled in.
fn print_labels(output: &Output, labels: &[Label]) -> Result<()> {
    let images = labels.iter().map(render).collect::<Result<Vec<_>>>()?;
    if let Some(path) = &output.preview {
        return save_previews(path, &images);
    }
    let port = output.device.choice()?;
    let job = Job {
        copies: output.copies,
        density: output.density.unwrap_or(labels[0].density),
        label_type: labels[0].label_type,
    };
    let terminal = std::io::stderr().is_terminal();
    BUSY.store(true, Ordering::Relaxed);
    open_printer(port.as_deref(), LOCK_TIMEOUT)?.print_pages(
        &images,
        job,
        &mut |done, total| {
            if terminal {
                eprint!("\rPrinted {done} of {total}");
            }
        },
    )?;
    if terminal {
        eprintln!();
    }
    let total = images.len() * output.copies;
    say!("Printed {total} label{}.", if total == 1 { "" } else { "s" });
    Ok(())
}

fn save_previews(path: &Path, images: &[Bitmap]) -> Result<()> {
    for (number, image) in images.iter().enumerate() {
        let mut target = path.to_owned();
        if images.len() > 1 {
            let mut name = path.file_stem().unwrap_or_default().to_owned();
            name.push(format!("-{}", number + 1));
            if let Some(extension) = path.extension() {
                name.push(".");
                name.push(extension);
            }
            target.set_file_name(name);
        }
        save_file(&target, &image.to_png())?;
    }
    Ok(())
}

fn save_file(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data).map_err(|error| Error::file(path, error))?;
    say!("Saved {}", path.display());
    Ok(())
}

fn quick_label(quick: &Quick) -> Result<Label> {
    let config = Config::load()?;
    let (width, height) = quick.size.unwrap_or((config.width, config.height));
    let label = Label::new(width, height);
    label.validate()?;
    Ok(label)
}

fn finish_quick(quick: &Quick, label: &Label) -> Result<()> {
    label.validate()?;
    print_labels(&quick.output, std::slice::from_ref(label))
}

fn qr_elements(label: &Label, data: String, caption: Option<String>) -> Vec<Element> {
    let (width, height) = (label.width, label.height);
    let code = Kind::Qr(Qr { data, ..Qr::default() });
    let mut side = width.min(height) - 2.0 * MARGIN;
    let Some(caption) = caption else {
        let (x, y) = ((width - side) / 2.0, (height - side) / 2.0);
        return vec![Element::new(x, y, side, side, code)];
    };
    let mut text = Text { text: caption, size: 24.0, ..Text::default() };
    if width > height {
        text.valign = Valign::Middle;
        let left = side + 2.0 * MARGIN;
        let caption = Element::new(left, MARGIN, width - left - MARGIN, side, Kind::Text(text));
        vec![Element::new(MARGIN, MARGIN, side, side, code), caption]
    } else {
        text.align = Align::Center;
        side = side.min(height * 0.7);
        let top = side + 2.0 * MARGIN;
        let (w, h) = (width - 2.0 * MARGIN, height - top - MARGIN);
        let caption = Element::new(MARGIN, top, w, h, Kind::Text(text));
        vec![Element::new((width - side) / 2.0, MARGIN, side, side, code), caption]
    }
}

/// Read a picture file as a data URI.
pub fn load_image(path: &Path) -> Result<String> {
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let kind = IMAGE_KINDS.iter().find(|(known, _)| *known == extension).ok_or_else(|| {
        let known: Vec<_> = IMAGE_KINDS.iter().map(|(known, _)| format!(".{known}")).collect();
        Error::label(format!("Unsupported picture type. Use {}.", known.join(", ")))
    })?;
    let data = std::fs::read(path).map_err(|error| Error::file(path, error))?;
    Ok(encode_data_uri(&data, kind.1))
}

fn fill_labels(template: &str, set: &[String], csv: Option<&str>) -> Result<Vec<Label>> {
    let label = if template.ends_with(".json") {
        Label::from_json(&store::read_text(template.as_ref())?)?
    } else {
        store::load_template(template)?
    };
    let mut values = Fields::new();
    for assignment in set {
        let (name, value) = assignment
            .split_once('=')
            .ok_or_else(|| Error::label(format!("--set needs FIELD=VALUE, got {assignment:?}.")))?;
        values.insert(name.into(), value.into());
    }
    let records = csv.map_or_else(|| Ok(vec![Fields::new()]), read_csv)?;
    records
        .into_iter()
        .map(|record| {
            let mut values = values.clone();
            values.extend(record);
            label.fill(&values)
        })
        .collect()
}

fn read_csv(path: &str) -> Result<Vec<Fields>> {
    let text = if path == "-" {
        let mut text = String::new();
        let read = std::io::stdin().read_to_string(&mut text);
        read.map_err(|error| Error::other(error.to_string()))?;
        text
    } else {
        store::read_text(path.as_ref())?
    };
    parse_csv(&text)
}

/// Read one set of values per row. The first line has the names of the fields.
pub fn parse_csv(text: &str) -> Result<Vec<Fields>> {
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
    let damaged = |error| Error::label(format!("The CSV file is damaged: {error}"));
    let names = reader.headers().map_err(damaged)?.clone();
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(damaged)?;
        // A short row leaves out fields, which only matters if the label uses them.
        let fields = names.iter().zip(&record);
        rows.push(fields.map(|(name, value)| (name.into(), value.into())).collect::<Fields>());
    }
    if rows.is_empty() {
        let message = "The CSV file has no rows. The first line must name the fields.";
        return Err(Error::label(message));
    }
    Ok(rows)
}

// Everything else

fn printers() -> Result<()> {
    let ports = serial::find_ports();
    for port in &ports {
        say!("{port}  (USB)");
    }
    let names = match bluetooth::find_names(LOCK_TIMEOUT) {
        Err(error) if error.kind == ErrorKind::BluetoothUnavailable => {
            eprintln!("{error}");
            Vec::new()
        }
        names => names?,
    };
    for name in &names {
        say!("bt:{name}  (Bluetooth)");
    }
    if ports.is_empty() && names.is_empty() {
        say!("No printers found. A printer that is connected to a phone does not show up.");
    }
    Ok(())
}

fn status(device: Device, json: bool) -> Result<()> {
    let port = device.choice()?;
    BUSY.store(true, Ordering::Relaxed);
    let status = open_printer(port.as_deref(), LOCK_TIMEOUT)?.status()?;
    if json {
        let text = serde_json::to_string_pretty(&status.to_value()).expect("plain data");
        say!("{text}");
        return Ok(());
    }
    let words = |value: Option<bool>, yes: &'static str, no: &'static str| match value {
        None => "unknown",
        Some(true) => yes,
        Some(false) => no,
    };
    let battery = status.battery.map_or("unknown".into(), |battery| format!("{battery}%"));
    say!("Printer   Niimbot {}, serial {}", status.model, status.serial);
    say!("Port      {}", status.port);
    say!("Firmware  {} (hardware {})", status.firmware, status.hardware);
    say!("Battery   {battery}");
    say!("Lid       {}", words(status.lid_closed, "closed", "open"));
    say!("Labels    {}", words(status.labels_loaded, "loaded", "missing"));
    if let (Some(used), Some(total)) = (status.roll_used, status.roll_total) {
        say!("Roll      {used} of {total} used");
    }
    Ok(())
}

fn designs(category: Option<&str>, preview: Option<PathBuf>) -> Result<()> {
    let mut categories = gallery::categories();
    categories.retain(|known| category.is_none_or(|wanted| known.name == wanted));
    if let Some(path) = preview {
        let names: Vec<_> = categories.into_iter().flat_map(|c| c.designs).collect();
        return save_file(&path, &gallery::overview(&names));
    }
    for category in categories {
        say!("{}", gallery::title(category.name));
        for name in category.designs {
            if let Some(label) = gallery::load(name) {
                describe(&format!("  {name}"), &label);
            }
        }
    }
    Ok(())
}

fn describe(name: &str, label: &Label) {
    let mut fields = label.field_names().join(", ");
    if fields.is_empty() {
        fields = "none".into();
    }
    say!("{name}  {}x{} mm  fields: {fields}", label.width, label.height);
}

fn templates(command: Templates) -> Result<()> {
    match command {
        Templates::List => {
            let names = store::list_templates();
            if names.is_empty() {
                say!(
                    "No templates yet. Create one with 'open-niimbot gui' or 'templates import', \
                     or see 'open-niimbot designs'."
                );
            }
            for name in names {
                match store::load_template(&name) {
                    Ok(label) => describe(&name, &label),
                    Err(error) => say!("{name}  (damaged: {error})"),
                }
            }
        }
        Templates::Export { name } => say_text(&store::load_template(&name)?.to_json()),
        Templates::Import { file, name, force } => {
            let label = Label::from_json(&store::read_text(&file)?)?;
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            let name = given(name).unwrap_or_else(|| stem.into_owned());
            if store::template_path(&name)?.exists() && !force {
                return Err(Error::label(format!(
                    "There already is a template named {name:?}. Use --force to replace it."
                )));
            }
            say!("Saved {}", store::save_template(&name, &label)?.display());
        }
        Templates::Delete { name } => {
            store::delete_template(&name)?;
            say!("Deleted {name}.");
        }
    }
    Ok(())
}

fn config(size: Option<(f64, f64)>, printer: Option<String>) -> Result<()> {
    let mut config = Config::load()?;
    let changed = size.is_some() || printer.is_some();
    if let Some((width, height)) = size {
        Label::new(width, height).validate()?;
        (config.width, config.height) = (width, height);
    }
    if let Some(printer) = printer {
        config.printer = Some(printer).filter(|printer| printer != "auto");
    }
    if changed {
        config.save()?;
    }
    say!("Label size  {}x{} mm", config.width, config.height);
    say!("Printer     {}", config.printer.as_deref().unwrap_or("auto"));
    say!("Files       {}", store::config_dir().display());
    Ok(())
}

fn open_app() -> Result<()> {
    let program = menu::program()?;
    let status = std::process::Command::new(&program).status();
    let status = status.map_err(|error| Error::file(&program, error))?;
    if !status.success() {
        return Err(Error::other("The app ended with an error."));
    }
    Ok(())
}
