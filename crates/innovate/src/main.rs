// A console window would open behind the app on Windows otherwise.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    innovate::launch::run();
}
