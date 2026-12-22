//! Design and print labels on a Niimbot B1 over USB or Bluetooth.

pub mod barcode;
pub mod bluetooth;
pub mod cli;
pub mod error;
pub mod gallery;
pub mod gui;
pub mod label;
pub mod menu;
pub mod printer;
pub mod protocol;
pub mod render;
pub mod serial;
pub mod simulator;
pub mod store;
pub mod text;

pub use error::{Error, Result};
