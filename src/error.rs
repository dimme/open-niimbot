//! Errors shown to users.

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PrinterNotFound,
    /// This computer has no Bluetooth, or it is switched off.
    BluetoothUnavailable,
    PrinterOff,
    PrinterBusy,
    /// The printer reported a problem, for example an open lid or no paper.
    PrinterFault,
    Communication,
    /// The label definition or its data is invalid.
    Label,
    TemplateNotFound,
    /// The user asked to stop.
    Stopped,
    Other,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: Kind,
    message: String,
}

impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { kind, message }
    }

    pub fn label(message: impl Into<String>) -> Self {
        Self::new(Kind::Label, message)
    }

    pub fn communication(message: impl Into<String>) -> Self {
        Self::new(Kind::Communication, message)
    }

    pub fn fault(message: impl Into<String>) -> Self {
        Self::new(Kind::PrinterFault, message)
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(Kind::Other, message)
    }

    /// An error about a file, which the messages of the system do not name.
    pub fn file(path: &std::path::Path, error: std::io::Error) -> Self {
        Self::other(format!("{}: {error}", path.display()))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
