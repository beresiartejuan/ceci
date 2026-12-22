//! Punto de entrada del binario: toda la lógica está en `client_lib` (lib.rs).
// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    client_lib::run()
}
