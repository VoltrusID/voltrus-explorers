// Release builds on Windows: GUI subsystem, no console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = opcua_explorer_lib::smoke_from_args(&args) {
        std::process::exit(code);
    }
    opcua_explorer_lib::run();
}
