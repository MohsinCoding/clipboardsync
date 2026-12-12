//! ClipboardSync: a tray app that receives your iPhone's clipboard over Tailscale.
#![windows_subsystem = "windows"]

mod app;
mod clipboard;
mod config;
mod firewall;
mod icon;
mod install;
mod imaging;
mod json;
mod net;
mod secret;
mod server;
mod setup;
mod startup;
mod sync;
mod tailnet;
mod trigger;
mod update;

/// Passed by the "Start with Windows" entry, so logging in doesn't pop up the setup window.
pub const STARTUP_ARG: &str = "--startup";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let launched_at_login = args.iter().any(|a| a == STARTUP_ARG);
    let portable = args.iter().any(|a| a == install::PORTABLE_ARG);
    // Started by an update: wait for the old copy to quit before taking over.
    let updated = args
        .iter()
        .position(|a| a == update::UPDATED_FROM_ARG)
        .and_then(|i| args.get(i + 1)?.parse::<u32>().ok())
        .inspect(|&pid| update::wait_for_exit(pid))
        .is_some();
    std::process::exit(app::run(launched_at_login, portable, updated));
}
