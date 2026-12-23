#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[cfg(windows)]
mod access;
#[cfg(windows)]
mod bar;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod pcm;
#[cfg(windows)]
mod sapi;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod speech;
#[cfg(windows)]
mod vault;

fn main() {
    #[cfg(windows)]
    shell::launch();
    #[cfg(not(windows))]
    eprintln!("Flowdive requires Windows 10/11 x64");
}
#[cfg(windows)]
mod driver;
#[cfg(windows)]
mod local_driver;
#[cfg(windows)]
mod native_input;

#[cfg(windows)]
mod companion;
