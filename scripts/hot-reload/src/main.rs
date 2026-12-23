// Keep the executable in its own package. dx skips replaying the executable's
// package when patching libraries, which would silently leave waku unchanged.
struct ReloadLog;

impl log::Log for ReloadLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target() == "gpui::hot_reload"
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            println!("[gpui] {}", record.args());
        }
    }

    fn flush(&self) {}
}

fn main() {
    if std::env::var_os("GODDARD_HOT_APP").is_none() {
        // dx owns this process. The watcher launches a signed copy with the
        // daemon credentials and GPUI reports its actual PID over the socket.
        let port =
            std::env::var("DIOXUS_DEVSERVER_PORT").expect("run via bun run dev --hot-reload");
        let build = std::env::var("DIOXUS_BUILD_ID").unwrap_or_else(|_| "0".into());
        println!("GODDARD_HOT_READY {port} {build}");
        loop {
            std::thread::park();
        }
    }

    log::set_logger(&ReloadLog).expect("install GPUI development logger");
    log::set_max_level(log::LevelFilter::Info);
    waku::run();
}
