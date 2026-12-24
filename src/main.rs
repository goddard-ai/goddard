// A GUI build must not open a console window behind the app. Debug builds
// keep the console subsystem so `cargo run` and the dev watcher still see
// stdout and panics.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--check-sparkle-protocol"))
    {
        if let Err(error) = waku::check_sparkle_protocol() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    waku::run();
}
