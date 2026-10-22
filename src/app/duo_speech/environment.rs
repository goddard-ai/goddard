//! Provision a persistent interpreter before the supervisor takes ownership.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context as _;

// A quick disable/enable can overlap the retiring worker's setup. Finish
// cancelling that setup before another thread changes the same environment.
static PROVISIONING: Mutex<()> = Mutex::new(());

pub(super) fn prepare(
    directory: &Path,
    receiver: &smol::channel::Receiver<serde_json::Value>,
) -> anyhow::Result<Option<PathBuf>> {
    let _guard = PROVISIONING
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if receiver.is_closed() {
        return Ok(None);
    }
    let interpreter = directory.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    });
    if !interpreter.is_file() {
        std::fs::create_dir_all(directory)
            .context("Could not create the Phonon runtime directory")?;
        if !run(
            uv().args([
                "venv",
                "--no-project",
                "--python",
                "3.11",
                "--allow-existing",
            ])
            .arg(directory),
            receiver,
            "create the Phonon Python environment",
        )? {
            return Ok(None);
        }
    }
    // `uv run --with ...` can use a temporary environment which disappears
    // as soon as uv exits. Install into our own venv instead. Copies also
    // survive cache cleanup when the user's uv link mode is `symlink`.
    if !run(
        uv().args(["pip", "install", "--python"])
            .arg(&interpreter)
            .args(["--link-mode", "copy", "ptts==0.4.1", "sounddevice==0.5.3"]),
        receiver,
        "install the Phonon Python dependencies",
    )? {
        return Ok(None);
    }
    anyhow::ensure!(
        interpreter.is_file(),
        "The Phonon Python interpreter is unavailable"
    );
    Ok(Some(interpreter))
}

fn uv() -> Command {
    let mut command = Command::new("uv");
    if let Some(path) = waku_client::command_env::executable_search_path() {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

fn run(
    command: &mut Command,
    receiver: &smol::channel::Receiver<serde_json::Value>,
    stage: &str,
) -> anyhow::Result<bool> {
    if receiver.is_closed() {
        return Ok(false);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not launch uv for Phonon; install uv and restart Goddard")?;
    loop {
        if receiver.is_closed() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("Could not {stage}"))?
        {
            anyhow::ensure!(status.success(), "Could not {stage}: {status}");
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires uv, Python 3.11 and access to the pinned Phonon packages"]
    fn duo_phonon_interpreter_survives_provisioning_exit_and_reuses_its_environment() {
        let directory = std::env::temp_dir().join(format!("duo-phonon-{}", uuid::Uuid::new_v4()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let (sender, receiver) = smol::channel::unbounded();
        let interpreter = prepare(&directory, &receiver).unwrap().unwrap();
        // Both uv processes have exited. A fresh process must still be able
        // to import the native speech and device packages from this venv.
        let output = Command::new(&interpreter)
            .args([
                "-c",
                "from importlib.metadata import version; import ptts, sounddevice; assert version('ptts') == '0.4.1'; assert version('sounddevice') == '0.5.3'",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            prepare(&directory, &receiver).unwrap(),
            Some(interpreter.clone())
        );
        // Retiring setup does not remove the installed runtime.
        drop(sender);
        assert_eq!(prepare(&directory, &receiver).unwrap(), None);
        assert!(interpreter.is_file());
    }
}
