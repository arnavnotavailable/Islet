#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod sys;
mod app;
mod core;
mod features;
mod render;
mod snapshot;
mod tray;
mod ui;
mod window;

fn main() {
    app::run();
}
