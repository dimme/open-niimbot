// Without this, Windows opens a terminal next to the app.
#![windows_subsystem = "windows"]

fn main() -> std::process::ExitCode {
    open_niimbot::gui::main()
}
