//! Explicit fake-host fixture for IPC qualification tests.
//! The independently pinned production launcher lives in waku-runtime-host.

use std::process::ExitCode;

#[cfg(unix)]
use std::{
    io::{BufRead, Write},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
#[cfg(unix)]
use waku_runtime::{
    adapter::AdapterFactory,
    contract::ProviderEvent,
    fake::FakeFactory,
    host::{HostOptions, RuntimeHost, SystemClock},
    registry::AdapterRegistry,
    server::RuntimeServer,
};

#[cfg(unix)]
fn run() -> ExitCode {
    let mut root: Option<PathBuf> = None;
    let mut namespace = "default".to_string();
    let mut pump_ms = 10u64;
    let mut fake = false;
    let mut fake_devin = false;
    let mut fake_codex = false;
    let mut event_stdin = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--namespace" => namespace = args.next().unwrap_or(namespace),
            "--pump-ms" => pump_ms = args.next().and_then(|v| v.parse().ok()).unwrap_or(pump_ms),
            // Deterministic-harness seam: real provider adapters register
            // here as their stages land; the fake is explicit opt-in only.
            "--enable-fake-adapter" => fake = true,
            "--enable-fake-devin" => fake_devin = true,
            "--enable-fake-codex" => fake_codex = true,
            "--event-stdin" => event_stdin = true,
            other => {
                eprintln!("waku-runtime-host: unknown argument {other}");
                eprintln!(
                    "usage: waku-runtime-host --root PATH [--namespace NAME] [--pump-ms N] [--enable-fake-adapter] [--enable-fake-devin] [--enable-fake-codex] [--event-stdin]"
                );
                return ExitCode::from(2);
            }
        }
    }
    let Some(root) = root else {
        eprintln!("usage: waku-runtime-host --root PATH [--namespace NAME] [--pump-ms N]");
        return ExitCode::from(2);
    };
    let mut registry = AdapterRegistry::new();
    let fake_factory = FakeFactory::new();
    let devin_factory = FakeFactory::new();
    if fake {
        registry.register(
            "fake",
            Arc::new(fake_factory.clone()) as Arc<dyn AdapterFactory>,
        );
    }
    if fake_codex {
        registry.register(
            "codex",
            Arc::new(fake_factory.clone()) as Arc<dyn AdapterFactory>,
        );
    }
    // Test-only alias for qualifying a product controller without launching
    // a real provider. This binary is not the production host.
    if fake_devin {
        registry.register(
            "devin",
            Arc::new(devin_factory.clone()) as Arc<dyn AdapterFactory>,
        );
    }
    let host = match RuntimeHost::open(
        &root,
        HostOptions::new(namespace),
        Arc::new(registry),
        Box::new(SystemClock),
    ) {
        Ok(host) => host,
        Err(error) => {
            eprintln!("waku-runtime-host: {error}");
            return ExitCode::FAILURE;
        }
    };
    let _server = match RuntimeServer::bind(host, &root, Duration::from_millis(pump_ms)) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("waku-runtime-host: {error}");
            return ExitCode::FAILURE;
        }
    };
    if event_stdin {
        // Explicit opt-in for isolated interoperability tests. The production
        // host never exposes an event injection interface.
        std::thread::spawn(move || {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Injection {
                session_id: uuid::Uuid,
                event: ProviderEvent,
            }
            let stdin = std::io::stdin();
            let mut stdout = std::io::stdout().lock();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                let accepted = serde_json::from_str::<Injection>(&line)
                    .ok()
                    .and_then(|request| {
                        fake_factory
                            .for_session(request.session_id)
                            .or_else(|| devin_factory.for_session(request.session_id))
                            .map(|adapter| {
                                adapter.emit(request.event);
                            })
                    })
                    .is_some();
                if writeln!(stdout, "{{\"accepted\":{accepted}}}").is_err()
                    || stdout.flush().is_err()
                {
                    break;
                }
            }
        });
    }
    // Parked forever: only an explicit drain command or a signal ends the
    // instance — never a parent's exit.
    loop {
        std::thread::park();
    }
}

#[cfg(unix)]
fn main() -> ExitCode {
    run()
}

#[cfg(not(unix))]
fn main() -> ExitCode {
    eprintln!("waku-runtime-host: unix-only transport in this stage");
    ExitCode::FAILURE
}
