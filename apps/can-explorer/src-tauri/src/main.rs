#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = can_explorer_lib::smoke_from_args(&args) {
        std::process::exit(code);
    }
    can_explorer_lib::run();
}
