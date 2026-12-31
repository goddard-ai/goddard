use super::{Binding, artifacts::Artifacts};
use anyhow::{Context as _, Result, ensure};
use std::{
    net::TcpListener,
    path::{Path, PathBuf},
};
use waku_protocol::workspace::QaConfig;

pub(super) struct Recipe {
    config: QaConfig,
    shell_target: Option<String>,
    pub(super) url: Option<url::Url>,
    pub(super) port: u16,
}

impl Recipe {
    pub(super) fn from_config(config: &QaConfig) -> Result<Self> {
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let open = config.open_targets.split('|').find_map(|entry| {
            let (_, target) = entry.split_once('=')?;
            let target = target.trim();
            (!target.is_empty()).then(|| target.to_owned())
        });
        let (url, shell_target) = match open {
            Some(open) if open.starts_with("http://") || open.starts_with("https://") => {
                let url = url::Url::parse(&open.replace("{port}", &port.to_string()))?;
                ensure!(
                    url.scheme() == "http"
                        && url.host_str() == Some("127.0.0.1")
                        && url.port_or_known_default() == Some(port)
                        && open.contains("{port}")
                        && url.username().is_empty()
                        && url.password().is_none(),
                    "Use http://127.0.0.1:{port} as the managed Open URL, with a literal {{port}} placeholder"
                );
                (Some(url), None)
            }
            other => (None, other),
        };
        ensure!(
            !config.dev_command.trim().is_empty() || shell_target.is_some(),
            "Configure a managed foreground dev or Open command"
        );
        Ok(Self {
            config: config.clone(),
            shell_target,
            url,
            port,
        })
    }

    pub(super) fn origin(&self) -> Option<String> {
        self.url
            .as_ref()
            .map(|url| url.origin().ascii_serialization())
    }
}

pub(super) struct TargetProcess {
    #[cfg(unix)]
    server: Option<OwnedGroup>,
    #[cfg(unix)]
    opener: Option<OwnedGroup>,
}

impl TargetProcess {
    pub(super) fn start(
        cwd: &Path,
        recipe: &Recipe,
        artifacts: &Artifacts,
        binding: &Binding,
        endpoint: &str,
    ) -> Result<Self> {
        #[cfg(not(unix))]
        {
            let _ = (cwd, recipe, artifacts, binding, endpoint);
            anyhow::bail!("Managed Guided QA targets are unavailable on this platform");
        }
        #[cfg(unix)]
        {
            use std::{
                fs::{self, OpenOptions},
                os::unix::fs::OpenOptionsExt,
                process::Command,
            };
            let runtime = &artifacts.runtime;
            let home = runtime.join("home");
            let profile = runtime.join("profile");
            let temporary = runtime.join("temp");
            for path in [&home, &profile, &temporary] {
                fs::create_dir(path)?;
            }
            let mut dev_config = recipe.config.clone();
            dev_config.dev_command = format!(
                "touch \"$GODDARD_QA_INSTALL_READY\" || exit 1\n{}",
                dev_config.dev_command,
            );
            let command = waku_protocol::workspace::qa_server_command(&dev_config);
            let log = OpenOptions::new()
                .create_new(true)
                .append(true)
                .mode(0o600)
                .open(runtime.join("target.log"))?;
            let launch = |script: &str, status_name: &str| -> Result<OwnedGroup> {
                let status = runtime.join(status_name);
                let mut process = Command::new("/bin/sh");
                process
                    .args(["-c", GUARDIAN, "goddard-qa"])
                    .arg(&status)
                    .arg(script)
                    .current_dir(cwd)
                    .env_clear()
                    .env(
                        "PATH",
                        crate::command_env::executable_search_path()
                            .context("Could not resolve the application tool path")?,
                    )
                    .env("HOME", &home)
                    .env("XDG_CONFIG_HOME", home.join(".config"))
                    .env("XDG_DATA_HOME", home.join(".local/share"))
                    .env("XDG_CACHE_HOME", home.join(".cache"))
                    .env("TMPDIR", &temporary)
                    .env("CARGO_TARGET_DIR", runtime.join("build"))
                    .env("MBX_DISABLE", "1")
                    .env("GODDARD_DATA_DIR", &profile)
                    .env("GODDARD_DEV_DATA_DIR", &profile)
                    .env("GODDARD_CACHE_DIR", runtime.join("cache"))
                    .env("GODDARD_QA_WS_URL", endpoint)
                    .env("GODDARD_QA_PORT", recipe.port.to_string())
                    .env("GODDARD_QA_INSTALL_READY", runtime.join("installed"))
                    .env("GODDARD_QA_PROFILE", &profile)
                    .env("GODDARD_QA_REVISION", &binding.revision)
                    .env("GODDARD_QA_FIXTURE", artifacts.fixture())
                    .env("GODDARD_QA_GUIDE_ADAPTER", artifacts.adapter())
                    .stdout(log.try_clone()?)
                    .stderr(log.try_clone()?);
                OwnedGroup::spawn(process, status)
            };
            let server = if recipe.config.dev_command.trim().is_empty() {
                None
            } else {
                Some(launch(&command.script, "dev.exit")?)
            };
            let opener = match recipe.shell_target.as_deref() {
                Some(script) => {
                    let script = if server.is_none() {
                        let mut config = recipe.config.clone();
                        config.dev_command = script.to_owned();
                        waku_protocol::workspace::qa_server_command(&config).script
                    } else {
                        format!(
                            "while [ ! -f \"$GODDARD_QA_INSTALL_READY\" ]; do sleep 1; done\n{script}"
                        )
                    };
                    Some(launch(&script, "open.exit")?)
                }
                None => None,
            };
            Ok(Self { server, opener })
        }
    }

    pub(super) fn check_running(&mut self) -> Result<()> {
        #[cfg(unix)]
        {
            if let Some(server) = &mut self.server {
                server.check(false)?;
            }
            if let Some(opener) = &mut self.opener {
                opener.check(self.server.is_some())?;
            }
            Ok(())
        }
        #[cfg(not(unix))]
        anyhow::bail!("Managed Guided QA targets are unavailable on this platform")
    }

    pub(super) fn capture_groups(&mut self) -> Result<Vec<i32>> {
        self.check_running()?;
        #[cfg(unix)]
        {
            Ok([self.opener.as_ref(), self.server.as_ref()]
                .into_iter()
                .flatten()
                .filter(|group| !group.exited)
                .map(|group| group.id)
                .collect())
        }
        #[cfg(not(unix))]
        Ok(Vec::new())
    }

    /// Drop is also safe from the window thread. Explicit retirement waits
    /// for the guardians on a worker before touching owned artifacts.
    pub(super) fn stop(&mut self) -> Result<()> {
        #[cfg(unix)]
        {
            let groups = [&mut self.opener, &mut self.server];
            for group in groups.into_iter().flatten() {
                group.control.take();
            }
            for group in [&mut self.opener, &mut self.server].into_iter().flatten() {
                group.wait()?;
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
const GUARDIAN: &str = r#"
group=$$
exec 3<&0
(
    IFS= read -r ignored <&3
    /bin/kill -KILL -- "-$group"
) &
guardian=$!
/bin/sh -c "$2" </dev/null 3<&-
code=$?
printf '%s\n' "$code" > "$1"
wait "$guardian"
"#;

#[cfg(unix)]
struct OwnedGroup {
    id: i32,
    control: Option<std::process::ChildStdin>,
    exited: bool,
    exit: std::sync::mpsc::Receiver<std::io::Result<()>>,
    status: PathBuf,
}

#[cfg(unix)]
impl OwnedGroup {
    fn spawn(mut command: std::process::Command, status: PathBuf) -> Result<Self> {
        use std::{os::unix::process::CommandExt, process::Stdio, sync::mpsc};
        command.process_group(0).stdin(Stdio::piped());
        let (send, exit) = mpsc::channel();
        let (notify, started) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("qa-target".into())
            .spawn(move || {
                let mut child = match command.spawn() {
                    Ok(child) => child,
                    Err(error) => {
                        let _ = notify.send(Err(error));
                        return;
                    }
                };
                let control = child.stdin.take().expect("QA guardian has piped stdin");
                let _ = notify.send(Ok((child.id() as i32, control)));
                let _ = send.send(child.wait().map(|_| ()));
            })?;
        let (id, control) = started.recv()??;
        Ok(Self {
            id,
            control: Some(control),
            exited: false,
            exit,
            status,
        })
    }

    fn check(&mut self, allow_successful_exit: bool) -> Result<()> {
        use std::{io::ErrorKind, sync::mpsc::TryRecvError};
        match self.exit.try_recv() {
            Ok(result) => {
                self.exited = true;
                result?;
            }
            Err(TryRecvError::Disconnected) => anyhow::bail!("The QA target guardian was lost"),
            Err(TryRecvError::Empty) => {}
        }
        ensure!(
            !self.exited && self.control.is_some(),
            "The managed QA target stopped"
        );
        match std::fs::read_to_string(&self.status) {
            Ok(code) => ensure!(
                allow_successful_exit && code.trim() == "0",
                "The configured QA command exited (status {}). See the target log.",
                code.trim()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn wait(&mut self) -> Result<()> {
        if !self.exited {
            self.exit
                .recv_timeout(std::time::Duration::from_secs(3))
                .context("QA target cleanup is still pending")??;
            self.exited = true;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod host_tests {
    use super::*;
    use std::{
        fs,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    use uuid::Uuid;

    #[test]
    fn closing_the_control_pipe_reaps_a_foreground_target() {
        let root = std::env::temp_dir().join(format!("goddard-qa-process-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let status = root.join("dev.exit");
        let started = root.join("started");
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", GUARDIAN, "test"])
            .arg(&status)
            .arg("touch started; exec sleep 30")
            .current_dir(&root)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut owned = OwnedGroup::spawn(command, status).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !started.exists() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        owned.check(false).unwrap();
        owned.control.take();
        owned.wait().unwrap();
        assert!(owned.check(false).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
