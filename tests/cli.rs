//! The command as people use it, with settings in a temporary folder.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

const ORDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/order.json");
const FIELDS: [&str; 8] =
    ["--set", "order_id=1", "--set", "customer=Anna", "--set", "items=Tea", "--set", "url=u"];

struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_open-niimbot"));
        command.args(arguments).stdin(Stdio::null());
        command.env("OPEN_NIIMBOT_CONFIG", self.path("config"));
        // Keeps the tests away from what the desktop remembers about files.
        command.env("DBUS_SESSION_BUS_ADDRESS", "disabled:").env("GIO_USE_VFS", "local");
        command.env("XDG_DATA_HOME", self.path("share")).env("APPDATA", self.path("Roaming"));
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    /// Run a command that has to work, and return what it says.
    fn ok(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Run a command that has to fail, and return the error.
    fn fail(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        assert_eq!(output.status.code(), Some(1), "{arguments:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn simulator(&self) -> String {
        format!("sim:{}", self.path("printed").display())
    }

    fn printed(&self) -> Vec<PathBuf> {
        let files = std::fs::read_dir(self.path("printed")).into_iter().flatten();
        files.map(|file| file.unwrap().path()).collect()
    }
}

fn size(path: &Path) -> (u32, u32) {
    image::image_dimensions(path).unwrap()
}

#[test]
fn print_template() {
    let home = Home::new();
    home.ok(&["templates", "import", ORDER]);
    assert!(home.fail(&["templates", "import", ORDER]).contains("--force"));
    let simulator = home.simulator();
    let command = [&["print", "order", "-n", "2", "--printer", &simulator], &FIELDS[..]].concat();
    assert_eq!(home.ok(&command), "Printed 2 labels.\n");
    let pages = home.printed();
    assert_eq!(pages.len(), 1);
    assert!(pages[0].to_str().unwrap().ends_with("-x2.png"));
    assert_eq!(size(&pages[0]), (384, 240));
}

#[test]
fn missing_field_prints_nothing() {
    let home = Home::new();
    let simulator = home.simulator();
    let error = home.fail(&["print", ORDER, "--set", "order_id=1", "--printer", &simulator]);
    assert!(error.contains("customer, items, url"), "{error}");
    assert!(home.printed().is_empty());
}

#[test]
fn csv() {
    let home = Home::new();
    let (data, simulator) = (home.path("orders.csv"), home.simulator());
    std::fs::write(&data, "\u{feff}order_id,customer,items\n1,Åsa,\"Tea, green\"\n2,Bo,\n")
        .unwrap();
    let data = data.to_str().unwrap();
    home.ok(&["print", ORDER, "--csv", data, "--set", "url=u", "--printer", &simulator]);
    assert_eq!(home.printed().len(), 2);
    // Several pictures are numbered.
    let target = home.path("a.b.png");
    let target = target.to_str().unwrap();
    home.ok(&["print", ORDER, "--csv", data, "--set", "url=u", "--preview", target]);
    assert!(home.path("a.b-1.png").exists() && home.path("a.b-2.png").exists());
    std::fs::write(home.path("empty.csv"), "order_id\n").unwrap();
    let empty = home.path("empty.csv");
    let error = home.fail(&["print", ORDER, "--csv", empty.to_str().unwrap()]);
    assert!(error.contains("no rows"), "{error}");
}

#[test]
fn quick_labels() {
    let home = Home::new();
    let (picture, target) = (home.path("in.png"), home.path("out.png"));
    image::GrayImage::from_fn(64, 64, |x, _| image::Luma([x as u8 * 4])).save(&picture).unwrap();
    for command in [
        &["text", r"Hello\nWorld", "--bold"][..],
        &["text", "-5"],
        &["qr", "https://example.com"],
        &["qr", "https://example.com", "--caption", "Scan me", "--size", "30x50"],
        &["barcode", "ABC-123"],
        &["image", picture.to_str().unwrap(), "--dither"],
    ] {
        home.ok(&[command, &["--preview", target.to_str().unwrap()]].concat());
        let image = image::open(&target).unwrap().into_luma8();
        assert!([0, 255].iter().all(|shade| image.pixels().any(|dot| dot.0[0] == *shade)));
        std::fs::remove_file(&target).unwrap();
    }
}

#[test]
fn status() {
    let home = Home::new();
    let simulator = home.simulator();
    let status = home.ok(&["status", "--json", "--printer", &simulator]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!((&status["battery"], &status["lid_closed"]), (&100.into(), &true.into()));
    assert!(home.ok(&["status", "--printer", &simulator]).contains("Roll      5 of 96 used"));
}

#[test]
fn config() {
    let home = Home::new();
    home.ok(&["config", "--size", "40x20", "--printer", "sim:/x"]);
    assert!(home.fail(&["config", "--size", "900x20"]).contains("mm wide"));
    let settings = home.ok(&["config"]);
    assert!(settings.contains("40x20 mm") && settings.contains("sim:/x"), "{settings}");
    assert!(home.ok(&["config", "--printer", "auto"]).contains("Printer     auto"));
}

#[test]
fn settings_of_older_versions_still_load() {
    let home = Home::new();
    std::fs::create_dir(home.path("config")).unwrap();
    let file = home.path("config/config.json");
    let old =
        r#"{"width": 40, "web_port": 17321, "allowed_origins": ["https://shop.example.com"]}"#;
    std::fs::write(&file, old).unwrap();
    assert!(home.ok(&["config"]).contains("40x30 mm"));
    std::fs::write(&file, "{").unwrap();
    assert!(home.fail(&["config"]).contains("is damaged"));
}

#[test]
fn template_names_stay_in_their_folder() {
    let home = Home::new();
    let long = "x".repeat(65);
    for name in ["../evil", "a/b", ".hidden", &long] {
        let error = home.fail(&["templates", "import", ORDER, "--name", name]);
        assert!(error.contains("not a usable template name"), "{error}");
    }
}

#[test]
fn own_templates_go_before_designs() {
    let home = Home::new();
    let design = home.ok(&["templates", "export", "jar"]);
    let file = home.path("mine.json");
    std::fs::write(&file, design.replacen("\"width\": 50", "\"width\": 55", 1)).unwrap();
    home.ok(&["templates", "import", file.to_str().unwrap(), "--name", "jar"]);
    assert!(home.ok(&["templates", "list"]).starts_with("jar  55x30 mm  fields: "));
    home.ok(&["templates", "delete", "jar"]);
    assert_eq!(home.ok(&["templates", "export", "jar"]), design);
    assert!(home.fail(&["templates", "delete", "jar"]).contains("no template named"));
    assert!(home.fail(&["print", "no-such-design"]).contains("no template named"));
}

#[test]
fn designs() {
    let home = Home::new();
    let keys = home.ok(&["designs", "keys"]);
    assert!(keys.contains("  key-tag  ") && !keys.contains("freezer"));
    assert!(home.ok(&["designs"]).contains("  freezer  "));
    let target = home.path("all.png");
    home.ok(&["designs", "cables", "--preview", target.to_str().unwrap()]);
    assert!(size(&target).1 > 240);
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn applications_menu() {
    let home = Home::new();
    assert!(home.ok(&["menu", "remove"]).contains("was not in"));
    let mut entry = PathBuf::new();
    // Adding again brings it up to date.
    for _ in 0..2 {
        entry = home.ok(&["menu", "add"]).trim().strip_prefix("Added ").unwrap().into();
        assert!(entry.starts_with(home.0.path()));
    }
    let data = std::fs::read(&entry).unwrap();
    let app = env!("CARGO_BIN_EXE_open-niimbot-gui");
    if cfg!(windows) {
        assert_eq!(data[..4], *b"L\0\0\0");
        let name: Vec<u8> =
            "open-niimbot-gui.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(data.windows(name.len()).any(|part| part == name));
    } else {
        assert!(String::from_utf8(data).unwrap().contains(&format!("Exec=\"{app}\"\n")));
        assert!(home.path("share/icons/hicolor/scalable/apps/open-niimbot.svg").exists());
        // Not every computer has this program.
        if let Ok(status) = Command::new("desktop-file-validate").arg(&entry).status() {
            assert!(status.success());
        }
    }
    home.ok(&["menu", "remove"]);
    assert!(!entry.exists());
}

#[test]
fn short_csv_rows_leave_out_fields() {
    let home = Home::new();
    std::fs::write(home.path("in.csv"), "name,note\nFlour,Fine\nSugar\n").unwrap();
    let (rows, preview) = (home.path("in.csv"), home.path("out.png"));
    let command = ["print", "jar", "--csv", rows.to_str().unwrap(), "--preview"];
    let command = [&command[..], &[preview.to_str().unwrap()]].concat();
    assert!(home.fail(&command).contains("note"));
    home.ok(&[&command[..], &["--set", "note="]].concat());
    assert!(home.path("out-2.png").exists());
}

#[test]
fn empty_options_count_as_left_out() {
    let home = Home::new();
    home.ok(&["config", "--printer", &home.simulator()]);
    assert!(home.ok(&["config", "--printer", ""]).contains("sim:"));
    home.ok(&["text", "Hi", "--printer", ""]);
    assert_eq!(std::fs::read_dir(home.path("printed")).unwrap().count(), 1);
}

#[test]
fn damaged_settings_only_matter_when_they_are_needed() {
    let home = Home::new();
    std::fs::create_dir_all(home.path("config")).unwrap();
    std::fs::write(home.path("config/config.json"), "{").unwrap();
    assert!(home.fail(&["status"]).contains("damaged"));
    home.ok(&["status", "--printer", &home.simulator()]);
}

#[test]
fn the_last_of_a_repeated_option_counts() {
    let home = Home::new();
    let out = home.path("out.png");
    home.ok(&["text", "Hi", "--size", "40x20", "--size", "20x10", "--prev", out.to_str().unwrap()]);
    assert_eq!(size(&out), (160, 80));
}
