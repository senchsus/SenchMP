// The window is Windows only; `--features preview` builds it on Linux for screenshots.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, feature = "preview"))]
mod gui;

fn main() {
    #[cfg(any(windows, feature = "preview"))]
    gui::run();
    #[cfg(not(any(windows, feature = "preview")))]
    eprintln!("Для запуска Sench MP нужна Windows.");
}
