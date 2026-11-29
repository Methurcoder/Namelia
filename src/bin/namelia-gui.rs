//! Windows / cross-platform desktop app (tray + windows). Shipped as `Namelia.exe` on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    namelia::cli::main_gui();
}
