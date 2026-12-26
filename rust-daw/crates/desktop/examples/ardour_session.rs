// SPDX-License-Identifier: GPL-3.0-or-later
//! Independent GPUI client for the protected lab-engine process.
//! Run with three absolute paths: trusted host, closed snapshot, existing copies directory.
#[cfg(target_os = "linux")]
#[path = "ardour_session/session.rs"]
mod session;
#[cfg(target_os = "linux")]
#[path = "ardour_session/ui.rs"]
mod ui;

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = session::Source::parse(std::env::args_os().skip(1))?;
    let title = source.original.display().to_string();
    let dest = source.copies.display().to_string();
    let (client, driver) = session::Client::new(source)?;
    ui::run(client, title, dest);
    driver.finish();
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Для текущей версии dawlab-engine требуется Linux.");
    std::process::exit(2);
}
