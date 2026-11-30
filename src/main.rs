#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod features;
mod render;
mod sys;
mod tray;
mod ui;
mod window;

fn main() {
    if let Err(e) = app::run() {
        sys::fatal(&format!("Islet could not start.\n\n{e}"));
        std::process::exit(1);
    }
}
