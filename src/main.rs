#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod crx;
mod engine;
mod filterlist;
mod prefs;
mod scripts;
mod shield;
mod shortcuts;
mod state;
mod store;
mod ui;

fn main() {
    let initial_url = std::env::args().nth(1);
    app::run(initial_url);
}
