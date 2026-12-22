//! The label designer.

mod canvas;
mod dialogs;
mod document;
mod inspector;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Button, CentralPanel, Context, FontData, FontDefinitions, FontFamily, Frame, Key,
    KeyboardShortcut, MenuBar, Modifiers, Panel, ScrollArea, Ui, ViewportBuilder, ViewportCommand,
};

use crate::error::Kind as ErrorKind;
use crate::label::{Kind, Label};
use crate::printer::{Job, LOCK_TIMEOUT, open_printer, request_stop};
use crate::render::render;
use crate::store::Config;
use crate::{Error, Result, bluetooth, cli, menu, serial, store};
use canvas::{Canvas, PROBLEM};
use dialogs::{Answer, ChoosePrinter, Designs, Dialog, Next, Open, Print, SaveAs};
use document::Document;
use inspector::{Inspector, Request, TITLES};

const STATUS_INTERVAL: Duration = Duration::from_secs(15);
/// Typing is grouped into one undo step per pause.
const TYPING_PAUSE: Duration = Duration::from_millis(400);
const SEARCHING: &str = "Looking for the printer...";

#[derive(Clone, Copy, PartialEq)]
enum Command {
    New,
    NewFromDesign,
    Open,
    Save,
    SaveAs,
    Import,
    Export,
    Print,
    AddToMenu,
    Quit,
    Undo,
    Redo,
    Duplicate,
    Delete,
    ToFront,
    ToBack,
    Insert(&'static str),
    ChoosePrinter,
    CheckPrinter,
}

const fn control(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND, key)
}

const fn control_shift(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), key)
}

/// Those with Shift go first, since the others would match them too.
const SHORTCUTS: [(Command, KeyboardShortcut); 13] = [
    (Command::NewFromDesign, control_shift(Key::N)),
    (Command::SaveAs, control_shift(Key::S)),
    (Command::Redo, control_shift(Key::Z)),
    (Command::Redo, control(Key::Y)),
    (Command::New, control(Key::N)),
    (Command::Open, control(Key::O)),
    (Command::Save, control(Key::S)),
    (Command::Print, control(Key::P)),
    (Command::Quit, control(Key::Q)),
    (Command::Undo, control(Key::Z)),
    (Command::Duplicate, control(Key::D)),
    (Command::ToFront, control(Key::CloseBracket)),
    (Command::ToBack, control(Key::OpenBracket)),
];

impl Command {
    fn title(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::NewFromDesign => "New from design...",
            Self::Open => "Open template...",
            Self::Save => "Save",
            Self::SaveAs => "Save as...",
            Self::Import => "Import file...",
            Self::Export => "Export file...",
            Self::Print => "Print...",
            Self::AddToMenu => "Add to applications menu",
            Self::Quit => "Quit",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Duplicate => "Duplicate",
            Self::Delete => "Delete",
            Self::ToFront => "Bring to front",
            Self::ToBack => "Send to back",
            Self::Insert(name) => {
                TITLES.iter().find(|(known, _)| *known == name).map_or("", |(_, title)| title)
            }
            Self::ChoosePrinter => "Choose printer...",
            Self::CheckPrinter => "Check printer now",
        }
    }

    fn button(self, ui: &Ui) -> Button<'static> {
        let shortcut = SHORTCUTS.iter().find(|(command, _)| *command == self);
        let shortcut = match self {
            Self::Delete => "Del".into(),
            _ => shortcut.map_or(String::new(), |(_, keys)| ui.ctx().format_shortcut(keys)),
        };
        Button::new(self.title()).shortcut_text(shortcut)
    }
}

/// What a file is chosen for.
#[derive(Clone, Copy)]
enum FileUse {
    Import,
    Export,
    Picture,
}

/// News from work in the background.
enum Message {
    /// What the printer on this port says.
    Status(Option<String>, String),
    File(FileUse, Option<PathBuf>),
    PrinterFound(String),
    SearchDone(String),
    Progress(usize, usize),
    Printed(Result<()>),
}

/// Lets work in the background report to the window, and wakes it up.
#[derive(Clone)]
struct Reporter {
    sender: Sender<Message>,
    ctx: Context,
}

impl Reporter {
    fn send(&self, message: Message) {
        let _ = self.sender.send(message);
        self.ctx.request_repaint();
    }
}

pub struct App {
    port: Option<String>,
    document: Document,
    canvas: Canvas,
    inspector: Inspector,
    dialog: Option<Dialog>,
    status: String,
    checking: bool,
    file_dialog_open: bool,
    /// When the label was last changed, if that is not in the history yet.
    changed: Option<Instant>,
    seen_version: u64,
    window_title: String,
    closing: bool,
    /// Whether something had the keyboard at the end of the last round.
    was_typing: bool,
    /// Whether and when to look at the printer again.
    next_poll: Option<Instant>,
    had_usb: bool,
    reporter: Reporter,
    messages: Receiver<Message>,
    work: Vec<JoinHandle<()>>,
}

impl App {
    pub fn new(ctx: &Context, port: Option<String>, watch_printer: bool) -> Self {
        let (sender, messages) = channel();
        let (config, problem) = match Config::load() {
            Ok(config) => (config, None),
            Err(error) => (Config::default(), Some(Dialog::Message(error.to_string()))),
        };
        let mut label = Label::new(config.width, config.height);
        if label.validate().is_err() {
            label = Label::default();
        }
        let mut app = Self {
            port: port.or(config.printer),
            document: Document::new(label, None, 0),
            canvas: Canvas::default(),
            inspector: Inspector::default(),
            dialog: problem,
            status: String::new(),
            checking: false,
            file_dialog_open: false,
            changed: None,
            seen_version: 0,
            window_title: String::new(),
            closing: false,
            was_typing: false,
            next_poll: None,
            had_usb: false,
            reporter: Reporter { sender, ctx: ctx.clone() },
            messages,
            work: Vec::new(),
        };
        if watch_printer {
            app.next_poll = Some(Instant::now() + STATUS_INTERVAL);
            app.had_usb = !serial::find_ports().is_empty();
            app.status = SEARCHING.into();
            app.check_printer();
        }
        app
    }

    /// Run something that takes a while without freezing the window.
    fn spawn(&mut self, work: impl FnOnce(&Reporter) + Send + 'static) {
        let reporter = self.reporter.clone();
        self.work.retain(|thread| !thread.is_finished());
        self.work.push(std::thread::spawn(move || work(&reporter)));
    }

    fn is_printing(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Print(dialog)) if dialog.printing)
    }

    // One round of the window

    /// The part that also runs while the window is minimised.
    fn background(&mut self, ctx: &Context) {
        while let Ok(message) = self.messages.try_recv() {
            self.receive(message);
        }
        self.poll_printer(ctx);
        if ctx.input(|input| input.viewport().close_requested()) && !self.closing {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.leave(Next::Close, ctx);
            if !self.closing {
                // There is a question to answer first.
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
    }

    /// `window` is missing in tests.
    fn show(&mut self, ui: &mut Ui, window: Option<&eframe::Frame>) {
        let ctx = ui.ctx().clone();
        let mut command = self.show_menu(ui);
        command = self.show_toolbar(ui).or(command);
        self.show_status_bar(ui);
        let panel = Panel::right("properties").resizable(false).exact_size(330.0);
        let panel = panel.frame(Frame::side_top_panel(ui.style()).inner_margin(12));
        let request = panel.show(ui, |ui| {
            let area = ScrollArea::vertical().auto_shrink(false);
            area.show(ui, |ui| self.inspector.show(ui, &mut self.document)).inner
        });
        if let Some(Request::ChoosePicture) = request.inner {
            self.choose_file(FileUse::Picture, window);
        }
        CentralPanel::no_frame().show(ui, |ui| self.canvas.show(ui, &mut self.document));

        let popup = ctx.any_popup_open();
        if self.dialog.is_none() {
            command = self.pressed_shortcut(&ctx).or(command);
            // Escape has already left the text box or list that it was meant for.
            if !ctx.egui_wants_keyboard_input() && !self.was_typing && !popup {
                canvas::keyboard(&ctx, &mut self.document);
            }
            if let Some(command) = command {
                self.run(command, &ctx, window);
            }
        }
        self.show_dialog(&ctx);
        self.group_typing(&ctx);
        self.update_title(&ctx);
        self.was_typing = ctx.egui_wants_keyboard_input();
    }

    fn show_menu(&self, ui: &mut Ui) -> Option<Command> {
        use Command::*;
        let mut chosen = None;
        let mut entry = |ui: &mut Ui, command: Command, enabled: bool| {
            if ui.add_enabled(enabled, command.button(ui)).clicked() {
                chosen = Some(command);
                ui.close();
            }
        };
        let selected = self.document.selection.is_some();
        Panel::top("menu").show(ui, |ui| {
            MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    for command in [New, NewFromDesign, Open, Save, SaveAs] {
                        entry(ui, command, true);
                    }
                    ui.separator();
                    entry(ui, Import, true);
                    entry(ui, Export, true);
                    ui.separator();
                    entry(ui, Print, true);
                    if menu::SUPPORTED {
                        ui.separator();
                        entry(ui, AddToMenu, true);
                    }
                    ui.separator();
                    entry(ui, Quit, true);
                });
                ui.menu_button("Edit", |ui| {
                    entry(ui, Undo, self.document.can_undo());
                    entry(ui, Redo, self.document.can_redo());
                    ui.separator();
                    for command in [Duplicate, Delete, ToFront, ToBack] {
                        entry(ui, command, selected);
                    }
                });
                ui.menu_button("Insert", |ui| {
                    for (name, _) in TITLES {
                        entry(ui, Insert(name), true);
                    }
                });
                ui.menu_button("Printer", |ui| {
                    entry(ui, ChoosePrinter, true);
                    entry(ui, CheckPrinter, !self.checking);
                });
            });
        });
        chosen
    }

    fn show_toolbar(&self, ui: &mut Ui) -> Option<Command> {
        use Command::*;
        let mut chosen = None;
        let mut button = |ui: &mut Ui, command: Command| {
            let title = command.title().trim_end_matches("...");
            if ui.button(title).clicked() {
                chosen = Some(command);
            }
        };
        let frame = Frame::side_top_panel(ui.style()).inner_margin(6);
        Panel::top("toolbar").frame(frame).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for command in [New, NewFromDesign, Open, Save] {
                    button(ui, command);
                }
                ui.separator();
                for (name, _) in TITLES {
                    button(ui, Insert(name));
                }
                ui.separator();
                button(ui, Print);
            });
        });
        chosen
    }

    fn show_status_bar(&self, ui: &mut Ui) {
        Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(PROBLEM, self.canvas.problem());
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| ui.add(egui::Label::new(&self.status).truncate()));
            });
        });
    }

    fn pressed_shortcut(&self, ctx: &Context) -> Option<Command> {
        let typing = ctx.text_edit_focused();
        let popup = ctx.any_popup_open();
        ctx.input_mut(|input| {
            for (command, keys) in &SHORTCUTS {
                // A text box has a history of its own.
                let own = typing && matches!(command, Command::Undo | Command::Redo);
                if !own && input.consume_shortcut(keys) {
                    return Some(*command);
                }
            }
            let delete = !typing && !popup && input.consume_key(Modifiers::NONE, Key::Delete);
            delete.then_some(Command::Delete)
        })
    }

    fn group_typing(&mut self, ctx: &Context) {
        if self.document.version != self.seen_version {
            self.seen_version = self.document.version;
            self.changed = Some(Instant::now());
        }
        if let Some(changed) = self.changed {
            let pointer_down = ctx.input(|input| input.pointer.any_down());
            if changed.elapsed() >= TYPING_PAUSE && !pointer_down {
                self.document.remember();
                self.changed = None;
            } else {
                ctx.request_repaint_after(TYPING_PAUSE);
            }
        }
    }

    fn update_title(&mut self, ctx: &Context) {
        let name = self.document.name.as_deref().unwrap_or("New label");
        let mark = if self.document.is_modified() { "*" } else { "" };
        let title = format!("{name}{mark} - OpenNiimbot");
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    // Commands

    fn run(&mut self, command: Command, ctx: &Context, window: Option<&eframe::Frame>) {
        self.document.remember();
        match command {
            Command::New => {
                let label = Label::new(self.document.label.width, self.document.label.height);
                self.leave(Next::Show(Box::new(label), None), ctx);
            }
            Command::NewFromDesign => self.dialog = Some(Dialog::Designs(Designs::default())),
            Command::Open => {
                let names = store::list_templates();
                self.dialog = Some(if names.is_empty() {
                    Dialog::Message("There are no saved templates yet.".into())
                } else {
                    Dialog::Open(Open::new(names))
                });
            }
            Command::Save => self.save(None, None, ctx),
            Command::SaveAs => {
                self.dialog = Some(Dialog::SaveAs(SaveAs::new(self.document.name.clone(), None)));
            }
            Command::Import => self.choose_file(FileUse::Import, window),
            Command::Export => self.choose_file(FileUse::Export, window),
            Command::Print => {
                self.canvas.refresh(ctx, &self.document);
                self.dialog = Some(match self.canvas.problem() {
                    "" => Dialog::Print(Print::new(self.document.label.clone())),
                    problem => Dialog::Message(problem.into()),
                });
            }
            Command::AddToMenu => {
                let added = menu::program().and_then(|program| menu::add(&program));
                self.dialog = Some(Dialog::Message(match added {
                    Ok(_) => "OpenNiimbot is now in the applications menu.".into(),
                    Err(error) => error.to_string(),
                }));
            }
            Command::Quit => self.leave(Next::Close, ctx),
            Command::Undo => self.document.undo(),
            Command::Redo => self.document.redo(),
            Command::Duplicate => self.document.duplicate(),
            Command::Delete => self.document.delete(),
            Command::ToFront => self.document.reorder(true),
            Command::ToBack => self.document.reorder(false),
            Command::Insert(name) => {
                if let Some(kind) = Kind::new(name) {
                    self.document.add(kind);
                }
            }
            Command::ChoosePrinter => {
                self.dialog = Some(Dialog::Printer(ChoosePrinter::new(self.port.clone())));
                self.search_printers();
            }
            Command::CheckPrinter => {
                self.status = SEARCHING.into();
                self.check_printer();
            }
        }
    }

    fn show_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let answer = dialog.show(ctx);
        let printing = matches!(&dialog, Dialog::Print(print) if print.printing);
        match answer {
            None => self.dialog = Some(dialog),
            Some(Answer::Cancel) => {
                if let Dialog::Print(mut print) = dialog
                    && printing
                {
                    // Closing halfway would cut the job off.
                    print.message = "Still printing, please wait.".into();
                    self.dialog = Some(Dialog::Print(print));
                }
            }
            Some(Answer::Save(name, next)) => self.save(name, next, ctx),
            Some(Answer::Discard(next)) => self.go_on(next, ctx),
            Some(Answer::Leave(next)) => self.leave(next, ctx),
            Some(Answer::Print(label, copies)) => {
                self.dialog = Some(dialog);
                self.print(label, copies);
            }
            Some(Answer::UsePrinter(port)) => {
                if let Err(error) = self.use_printer(port) {
                    self.dialog = Some(Dialog::Message(error.to_string()));
                }
            }
            Some(Answer::SearchPrinters) => {
                self.dialog = Some(dialog);
                self.search_printers();
            }
        }
    }

    /// Go on to something else, but ask about unsaved changes first.
    fn leave(&mut self, next: Next, ctx: &Context) {
        if self.is_printing() {
            if let Some(Dialog::Print(print)) = &mut self.dialog {
                print.message = "Still printing, please wait.".into();
            }
        } else if self.document.is_modified() {
            self.dialog = Some(Dialog::Unsaved(next));
        } else {
            self.go_on(next, ctx);
        }
    }

    fn go_on(&mut self, next: Next, ctx: &Context) {
        match next {
            Next::Show(label, name) => {
                self.document = Document::new(*label, name, self.document.version + 1);
            }
            Next::Close => {
                self.closing = true;
                // Letting go of the printer may take a moment, nobody has to watch.
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// Save under this name, or the one that the label has, or ask for one.
    fn save(&mut self, name: Option<String>, next: Option<Next>, ctx: &Context) {
        let Some(name) = name.or_else(|| self.document.name.clone()) else {
            self.dialog = Some(Dialog::SaveAs(SaveAs::new(None, next)));
            return;
        };
        match store::save_template(&name, &self.document.label) {
            Ok(_) => {
                self.document.mark_saved(name);
                if let Some(next) = next {
                    self.go_on(next, ctx);
                }
            }
            Err(error) => self.dialog = Some(Dialog::Message(error.to_string())),
        }
    }

    // Files

    fn choose_file(&mut self, purpose: FileUse, window: Option<&eframe::Frame>) {
        if std::mem::replace(&mut self.file_dialog_open, true) {
            return;
        }
        // Nothing else can be done until there is an answer.
        self.dialog = Some(Dialog::File);
        let mut dialog = rfd::AsyncFileDialog::new();
        if let Some(window) = window {
            dialog = dialog.set_parent(window);
        }
        dialog = match purpose {
            FileUse::Import => dialog.set_title("Import label").add_filter("Labels", &["json"]),
            FileUse::Export => {
                let name = self.document.name.as_deref().unwrap_or("label");
                let dialog = dialog.set_title("Export label").add_filter("Labels", &["json"]);
                dialog.set_file_name(format!("{name}.json"))
            }
            FileUse::Picture => {
                let kinds = cli::IMAGE_KINDS.map(|(extension, _)| extension);
                dialog.set_title("Choose a picture").add_filter("Pictures", &kinds)
            }
        };
        // Some systems want the dialog to be made here, but the wait must not be.
        let export = matches!(purpose, FileUse::Export);
        let (save, pick) = if export {
            (Some(dialog.save_file()), None)
        } else {
            (None, Some(dialog.pick_file()))
        };
        self.spawn(move |reporter| {
            let runtime = tokio::runtime::Builder::new_current_thread().build();
            let chosen = runtime.ok().and_then(|runtime| {
                runtime.block_on(async {
                    match (save, pick) {
                        (Some(save), _) => save.await,
                        (_, Some(pick)) => pick.await,
                        _ => None,
                    }
                })
            });
            let path = chosen.map(|file| file.path().to_owned());
            reporter.send(Message::File(purpose, path));
        });
    }

    fn use_file(&mut self, purpose: FileUse, path: PathBuf) -> Result<()> {
        match purpose {
            FileUse::Import => {
                let label = Label::from_json(&store::read_text(&path)?)?;
                let ctx = self.reporter.ctx.clone();
                self.leave(Next::Show(Box::new(label), None), &ctx);
            }
            FileUse::Export => std::fs::write(&path, self.document.label.to_json())
                .map_err(|error| Error::file(&path, error))?,
            FileUse::Picture => {
                let source = cli::load_image(&path)?;
                if let Some(Kind::Picture(picture)) =
                    self.document.selected().map(|element| &mut element.kind)
                {
                    picture.src = source;
                    self.document.touch();
                    self.document.remember();
                }
            }
        }
        Ok(())
    }

    // Printer

    fn receive(&mut self, message: Message) {
        match message {
            Message::Status(port, text) => {
                self.checking = false;
                if port == self.port {
                    self.status = text;
                } else {
                    self.check_printer(); // Another one was chosen meanwhile.
                }
            }
            Message::File(purpose, path) => {
                self.file_dialog_open = false;
                if !matches!(self.dialog, Some(Dialog::File)) {
                    return; // cancelled in this window
                }
                self.dialog = None;
                if let Some(Err(error)) = path.map(|path| self.use_file(purpose, path)) {
                    self.dialog = Some(Dialog::Message(error.to_string()));
                }
            }
            Message::PrinterFound(port) => {
                if let Some(Dialog::Printer(dialog)) = &mut self.dialog {
                    dialog.add(port);
                }
            }
            Message::SearchDone(problem) => {
                if let Some(Dialog::Printer(dialog)) = &mut self.dialog {
                    (dialog.searching, dialog.message) = (false, problem);
                }
            }
            Message::Progress(done, total) => {
                if let Some(Dialog::Print(dialog)) = &mut self.dialog {
                    dialog.progress = (done, total);
                }
            }
            Message::Printed(result) => {
                if let Some(Dialog::Print(dialog)) = &mut self.dialog {
                    dialog.printing = false;
                    dialog.message =
                        result.map_or_else(|error| error.to_string(), |()| "Printed.".into());
                }
                self.check_printer();
            }
        }
    }

    fn print(&mut self, label: Label, copies: usize) {
        let port = self.port.clone();
        self.spawn(move |reporter| {
            let print = || {
                let image = render(&label)?;
                let job = Job { copies, density: label.density, label_type: label.label_type };
                let mut printer = open_printer(port.as_deref(), LOCK_TIMEOUT)?;
                printer.print_pages(&[image], job, &mut |done, total| {
                    reporter.send(Message::Progress(done, total));
                })
            };
            reporter.send(Message::Printed(guarded(print)));
        });
    }

    fn search_printers(&mut self) {
        self.spawn(|reporter| {
            for port in serial::find_ports() {
                reporter.send(Message::PrinterFound(port));
            }
            let problem = match bluetooth::find_names(LOCK_TIMEOUT) {
                Ok(names) => {
                    for name in names {
                        reporter.send(Message::PrinterFound(format!("bt:{name}")));
                    }
                    String::new()
                }
                Err(error) => error.to_string(),
            };
            reporter.send(Message::SearchDone(problem));
        });
    }

    fn use_printer(&mut self, port: Option<String>) -> Result<()> {
        let mut config = Config::load()?;
        config.printer.clone_from(&port);
        config.save()?;
        self.port = port;
        self.status = SEARCHING.into();
        self.check_printer();
        Ok(())
    }

    /// Keep the status current, but only over USB.
    ///
    /// Connecting over Bluetooth this often would keep the printer from
    /// switching itself off, and phones from reaching it.
    fn poll_printer(&mut self, ctx: &Context) {
        let Some(next) = self.next_poll else { return };
        let wait = next.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            self.next_poll = Some(Instant::now() + STATUS_INTERVAL);
            ctx.request_repaint_after(STATUS_INTERVAL);
            let has_usb = !serial::find_ports().is_empty();
            if !self.is_printing() && should_poll(self.port.as_deref(), has_usb, self.had_usb) {
                self.check_printer();
            }
            self.had_usb = has_usb;
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    fn check_printer(&mut self) {
        if std::mem::replace(&mut self.checking, true) {
            return;
        }
        let port = self.port.clone();
        self.spawn(move |reporter| {
            let status = guarded(|| Ok(describe_printer(port.as_deref())));
            reporter.send(Message::Status(port, status.unwrap_or_else(|error| error.to_string())));
        });
    }
}

/// Turn a crash into an error, since the window waits for an answer.
fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err(Error::other("Something went wrong inside the program.")))
}

fn should_poll(port: Option<&str>, has_usb: bool, had_usb: bool) -> bool {
    match port {
        Some(port) => !port.starts_with("bt"),
        None => has_usb || had_usb,
    }
}

fn describe_printer(port: Option<&str>) -> String {
    let status = open_printer(port, Duration::ZERO).and_then(|mut printer| printer.status());
    let status = match status {
        Ok(status) => status,
        Err(error) if error.kind == ErrorKind::PrinterBusy => return "Printer: busy".into(),
        Err(error) => return error.to_string(),
    };
    let bluetooth = if status.port.starts_with("bt:") { " (Bluetooth)" } else { "" };
    let mut parts = vec![format!("Printer: {}{bluetooth}", status.model)];
    if status.lid_closed == Some(false) {
        parts.push("lid open".into());
    }
    if status.labels_loaded == Some(false) {
        parts.push("no labels".into());
    }
    parts.extend(status.battery.map(|battery| format!("battery {battery}%")));
    if let (Some(used), Some(total)) = (status.roll_used, status.roll_total) {
        parts.push(format!("{used} of {total} labels used"));
    }
    parts.join(", ")
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.background(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.show(ui, Some(frame));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Let go of the printer properly, so that others can reach it.
        request_stop();
        if !self.file_dialog_open {
            for thread in self.work.drain(..) {
                let _ = thread.join();
            }
        }
    }
}

fn set_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    for (name, data) in [
        ("sans", include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").as_slice()),
        ("mono", include_bytes!("../../assets/fonts/NotoSansMono-Regular.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), FontData::from_static(data).into());
    }
    fonts.families.insert(FontFamily::Proportional, vec!["sans".into()]);
    fonts.families.insert(FontFamily::Monospace, vec!["mono".into(), "sans".into()]);
    ctx.set_fonts(fonts);
}

pub fn main() -> ExitCode {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png"));
    let mut viewport = ViewportBuilder::default()
        .with_app_id("open-niimbot")
        .with_title("OpenNiimbot")
        .with_inner_size([1080.0, 680.0])
        .with_min_inner_size([640.0, 420.0]);
    if let Ok(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    static STARTED: AtomicBool = AtomicBool::new(false);
    let create: eframe::AppCreator = Box::new(|creation| {
        STARTED.store(true, Ordering::Relaxed);
        set_fonts(&creation.egui_ctx);
        Ok(Box::new(App::new(&creation.egui_ctx, None, true)))
    });
    // Missing system libraries end in a panic rather than an error.
    let run = || eframe::run_native("OpenNiimbot", options, create);
    let problem = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(Ok(())) => return ExitCode::SUCCESS,
        Ok(Err(error)) => error.to_string(),
        Err(panic) if STARTED.load(Ordering::Relaxed) => std::panic::resume_unwind(panic),
        Err(_) => "a system library is missing.".into(),
    };
    let message = format!("The window could not be opened: {problem}");
    eprintln!("{message}");
    if cfg!(target_os = "linux") {
        let hint = "It needs a desktop, and the system packages that the README lists.";
        eprintln!("{hint}");
        // Started from the menu, nobody sees the text above.
        let mut notify = std::process::Command::new("notify-send");
        let _ = notify
            .args(["OpenNiimbot", &format!("The window could not be opened. {hint}")])
            .status();
    } else {
        rfd::MessageDialog::new().set_title("OpenNiimbot").set_description(message).show();
    }
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use std::cell::{RefCell, RefMut};
    use std::rc::Rc;

    use eframe::egui::{Event, PointerButton, Pos2, accesskit::Role, pos2, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    /// The window without a screen, with settings in a temporary folder.
    struct Window {
        harness: Harness<'static>,
        app: Rc<RefCell<Option<App>>>,
        folder: tempfile::TempDir,
    }

    impl Window {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            // The tests in this program that need settings all use this function.
            static SETTINGS: std::sync::Once = std::sync::Once::new();
            SETTINGS.call_once(|| {
                let settings = tempfile::tempdir().unwrap().keep();
                // SAFETY: runs once, before the first window of any test reads it.
                unsafe { std::env::set_var("OPEN_NIIMBOT_CONFIG", settings) };
            });
            let port = format!("sim:{}", folder.path().join("printed").display());
            let app: Rc<RefCell<Option<App>>> = Rc::default();
            let shown = app.clone();
            let mut harness =
                Harness::builder().with_size(vec2(1080.0, 680.0)).build_ui(move |ui| {
                    match &mut *shown.borrow_mut() {
                        Some(app) => {
                            app.background(&ui.ctx().clone());
                            app.show(ui, None);
                        }
                        None => set_fonts(ui.ctx()), // for the next round
                    }
                });
            *app.borrow_mut() = Some(App::new(&harness.ctx, Some(port), false));
            harness.run();
            Self { harness, app, folder }
        }

        fn app(&self) -> RefMut<'_, App> {
            RefMut::map(self.app.borrow_mut(), |app| app.as_mut().unwrap())
        }

        fn click(&mut self, role: Role, title: &str) {
            self.harness.get_by_role_and_label(role, title).click();
            self.harness.run();
        }

        fn press(&mut self, modifiers: Modifiers, key: Key) {
            self.harness.key_press_modifiers(modifiers, key);
            self.harness.run();
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for event in [
                Event::PointerMoved(from),
                button(from, true),
                Event::PointerMoved(to),
                button(to, false),
            ] {
                self.harness.event(event);
                self.harness.step();
            }
            self.harness.run();
        }

        /// Wait for work in the background.
        fn wait(&mut self, done: impl Fn(&App) -> bool) {
            for _ in 0..500 {
                self.harness.step();
                if done(&self.app()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("it takes too long");
        }

        fn has(&self, text: &str) -> bool {
            self.harness.query_by_label_contains(text).is_some()
        }
    }

    #[test]
    fn typing_updates_the_label_and_is_one_undo_step() {
        let mut window = Window::new();
        window.click(Role::Button, "Text");
        let editor = window.harness.get_by_role(Role::MultilineTextInput);
        editor.focus();
        window.harness.run();
        window.press(Modifiers::COMMAND, Key::A);
        for text in ["Hello", " {name}"] {
            window.harness.event(Event::Text(text.into()));
            window.harness.run();
        }
        // The keys that move and delete elements belong to the text box now.
        window.press(Modifiers::NONE, Key::ArrowLeft);
        window.press(Modifiers::NONE, Key::Delete);
        {
            let app = window.app();
            let element = &app.document.label.elements[0];
            assert!(matches!(&element.kind, Kind::Text(text) if text.text == "Hello {name"));
            assert_eq!(element.x, 2.0);
        }
        window.app().document.undo();
        let app = window.app();
        let element = &app.document.label.elements[0];
        assert!(matches!(&element.kind, Kind::Text(text) if text.text == "Text"));
    }

    #[test]
    fn move_and_resize_with_the_mouse() {
        let mut window = Window::new();
        window.click(Role::Button, "Box");
        let position = |window: &Window| {
            let app = window.app();
            let element = &app.document.label.elements[0];
            (element.x, element.y, element.w, element.h)
        };
        assert_eq!(position(&window), (2.0, 2.0, 25.0, 12.0));
        // The label fills the width between the edge of the window and the panel.
        let scale = (1080.0 - 330.0 - 48.0) / 50.0;
        let middle = window.harness.ctx.input(|input| input.content_rect()).center();
        let close = |found: (f64, f64, f64, f64), wanted: (f64, f64, f64, f64)| {
            let pairs = [
                (found.0, wanted.0),
                (found.1, wanted.1),
                (found.2, wanted.2),
                (found.3, wanted.3),
            ];
            assert!(pairs.iter().all(|(a, b)| (a - b).abs() <= 0.5), "{found:?} {wanted:?}");
        };
        let start = pos2(24.0 + 14.5 * scale, middle.y - 5.0 * scale);
        window.drag(start, start + vec2(5.0 * scale, 0.0));
        close(position(&window), (7.0, 2.0, 25.0, 12.0));
        // The keyboard moves it as well.
        window.press(Modifiers::NONE, Key::ArrowDown);
        window.press(Modifiers::SHIFT, Key::ArrowRight);
        close(position(&window), (8.0, 2.25, 25.0, 12.0));
        window.press(Modifiers::COMMAND, Key::Z);
        window.press(Modifiers::COMMAND, Key::Z);
        window.press(Modifiers::COMMAND, Key::Z);
        close(position(&window), (2.0, 2.0, 25.0, 12.0));
        window.press(Modifiers::NONE, Key::Escape);
        assert_eq!(window.app().document.selection, None);
    }

    #[test]
    fn save_open_and_unsaved_changes() {
        let mut window = Window::new();
        window.click(Role::Button, "Line");
        window.click(Role::Button, "Save");
        assert!(window.has("Save template"));
        window.harness.event(Event::Text("mine".into()));
        window.harness.run();
        window.press(Modifiers::NONE, Key::Enter);
        assert!(window.app().dialog.is_none());
        assert_eq!(store::load_template("mine").unwrap(), window.app().document.label);
        assert!(!window.app().document.is_modified());

        window.press(Modifiers::NONE, Key::Delete);
        assert!(window.app().document.is_modified());
        window.click(Role::Button, "New");
        assert!(window.has("Save the changes"));
        window.click(Role::Button, "Cancel");
        assert_eq!(window.app().document.name.as_deref(), Some("mine"));
        window.click(Role::Button, "New");
        window.click(Role::Button, "Discard");
        assert_eq!(window.app().document.name, None);

        window.press(Modifiers::COMMAND, Key::O);
        window.click(Role::Button, "Open");
        assert_eq!(window.app().document.label.elements.len(), 1);
        window.press(Modifiers::COMMAND, Key::O);
        window.click(Role::Button, "Delete");
        assert!(store::load_template("mine").is_ok());
        window.click(Role::Button, "Yes, delete");
        assert!(store::load_template("mine").is_err());
        window.click(Role::Button, "Cancel"); // also when the list is empty
        assert!(window.app().dialog.is_none());
    }

    #[test]
    fn new_from_design() {
        let mut window = Window::new();
        window.click(Role::Button, "New from design");
        window.click(Role::ListBoxOption, "Network cable");
        window.press(Modifiers::NONE, Key::Enter);
        let app = window.app();
        assert!(app.dialog.is_none());
        assert_eq!(app.document.label, crate::gallery::load("network-cable").unwrap());
        assert_eq!(app.document.name, None); // saving asks for a name
        assert_eq!(app.canvas.problem(), "");
    }

    #[test]
    fn print() {
        let mut window = Window::new();
        window.click(Role::Button, "Text");
        if let Some(element) = window.app().document.selected() {
            element.kind = Kind::new("text").unwrap();
            if let Kind::Text(text) = &mut element.kind {
                text.text = "Hi {name}".into();
            }
        }
        window.press(Modifiers::COMMAND, Key::P);
        window.harness.event(Event::Text("Anna".into()));
        window.harness.step();
        if let Some(Dialog::Print(dialog)) = &mut window.app().dialog {
            assert_eq!(dialog.fields["name"], "Anna");
            dialog.copies = 2;
        }
        window.harness.key_press(Key::Enter);
        window.wait(|app| {
            matches!(&app.dialog, Some(Dialog::Print(dialog)) if dialog.message == "Printed.")
        });
        let pages: Vec<_> =
            std::fs::read_dir(window.folder.path().join("printed")).unwrap().flatten().collect();
        assert_eq!(pages.len(), 1);
        assert!(pages[0].file_name().to_str().unwrap().ends_with("x2.png"));
        window.wait(|app| app.status.contains("battery 100%"));
    }

    fn position(window: &Window) -> (f64, f64) {
        let app = window.app();
        let element = &app.document.label.elements[0];
        (element.x, element.y)
    }

    #[test]
    fn closing_asks_about_unsaved_changes_even_when_minimised() {
        let mut window = Window::new();
        window.click(Role::Button, "Line");
        let ctx = window.harness.ctx.clone();
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.events.push(egui::ViewportEvent::Close);
        let app = window.app.clone();
        // Only this part runs then.
        let output = ctx.run_ui(input, |ui| {
            app.borrow_mut().as_mut().unwrap().background(&ui.ctx().clone());
        });
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(commands.contains(&ViewportCommand::CancelClose));
        assert!(matches!(window.app().dialog, Some(Dialog::Unsaved(Next::Close))));
    }

    #[test]
    fn numbers_with_a_comma_or_unit() {
        let mut window = Window::new();
        window.click(Role::Button, "Box");
        for (text, value) in [("12,5", 12.5), ("7.25 mm", 7.25), ("nan", 7.25)] {
            window.click(Role::SpinButton, "X");
            window.harness.event(Event::Text(text.into()));
            window.harness.run();
            window.press(Modifiers::NONE, Key::Enter);
            assert_eq!(position(&window).0, value, "{text}");
        }
    }

    #[test]
    fn keys_in_a_list_do_not_reach_the_label() {
        let mut window = Window::new();
        window.click(Role::Button, "Text");
        window.click(Role::ComboBox, "Align");
        window.press(Modifiers::NONE, Key::ArrowDown);
        window.press(Modifiers::NONE, Key::Delete);
        assert_eq!(position(&window), (2.0, 2.0));
        window.press(Modifiers::NONE, Key::Escape);
        assert_eq!(window.app().document.selection, Some(0));
        // Nor does the Escape that leaves a text box.
        window.harness.get_by_role(Role::MultilineTextInput).focus();
        window.harness.run();
        window.press(Modifiers::NONE, Key::Escape);
        assert_eq!(window.app().document.selection, Some(0));
        window.press(Modifiers::NONE, Key::Escape);
        assert_eq!(window.app().document.selection, None);
    }

    #[test]
    fn undo_in_a_text_box_stays_in_its_label() {
        let mut window = Window::new();
        let type_text = |window: &mut Window| {
            window.click(Role::Button, "Text");
            window.harness.get_by_role(Role::MultilineTextInput).focus();
            window.harness.run();
        };
        type_text(&mut window);
        for text in ["one", "two"] {
            window.harness.event(Event::Text(text.into()));
            window.harness.run_steps(120);
        }
        window.click(Role::Button, "New");
        window.click(Role::Button, "Discard");
        type_text(&mut window);
        window.press(Modifiers::COMMAND, Key::Z);
        let app = window.app();
        let kind = &app.document.label.elements[0].kind;
        assert!(matches!(kind, Kind::Text(text) if text.text == "Text"), "{kind:?}");
    }

    #[test]
    fn looking_at_an_element_does_not_change_it() {
        let mut window = Window::new();
        let json = r#"{"elements": [{"type": "rect", "w": 10, "h": 0.2, "thickness": 0}]}"#;
        window.app().document = Document::new(Label::from_json(json).unwrap(), None, 50);
        window.app().document.selection = Some(0);
        window.harness.run();
        assert!(!window.app().document.is_modified());
    }

    #[test]
    fn lists_follow_the_arrow_keys() {
        let mut window = Window::new();
        window.click(Role::Button, "New from design");
        window.press(Modifiers::NONE, Key::ArrowDown);
        window.press(Modifiers::NONE, Key::ArrowRight);
        window.press(Modifiers::NONE, Key::Enter);
        // Four fit in a row, so this is the sixth.
        let designs = crate::gallery::categories().into_iter().flat_map(|c| c.designs);
        let sixth = crate::gallery::load(designs.collect::<Vec<_>>()[5]).unwrap();
        assert_eq!(window.app().document.label, sixth);
    }

    #[test]
    fn files_only_arrive_while_waiting_for_one() {
        let mut window = Window::new();
        let file = window.folder.path().join("label.json");
        std::fs::write(&file, Label::new(20.0, 20.0).to_json()).unwrap();
        let reporter = window.app().reporter.clone();
        reporter.send(Message::File(FileUse::Import, Some(file.clone())));
        window.harness.run();
        assert_eq!(window.app().document.label.width, 50.0);
        window.app().dialog = Some(Dialog::File);
        reporter.send(Message::File(FileUse::Import, Some(file)));
        window.harness.run();
        assert_eq!(window.app().document.label.width, 20.0);
        assert!(window.app().dialog.is_none());
    }

    #[test]
    fn crashes_in_the_background_become_errors() {
        assert!(guarded(|| Ok(1)).is_ok());
        assert!(guarded::<()>(|| panic!("this is part of the test")).is_err());
    }

    #[test]
    fn choose_printer() {
        let mut dialog = ChoosePrinter::new(Some("bt:B1-A1".into()));
        dialog.add("/dev/ttyACM0".into());
        dialog.add("bt:B1-A1".into());
        assert_eq!(dialog.ports, [None, Some("bt:B1-A1".into()), Some("/dev/ttyACM0".into())]);
    }

    #[test]
    fn only_usb_is_checked_again_and_again() {
        for port in ["bt:B1-A1", "bt"] {
            assert!(!should_poll(Some(port), true, true));
        }
        assert!(should_poll(Some("/dev/ttyACM0"), false, false));
        assert!(should_poll(None, true, false));
        assert!(should_poll(None, false, true)); // unplugged, so look once more
        assert!(!should_poll(None, false, false));
    }
}
