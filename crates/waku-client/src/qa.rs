//! Local QA terminal commands, shared by desktop clients.
pub use waku_protocol::workspace::qa_server_command as server_command;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use waku_protocol::workspace::QaConfig;

    #[test]
    fn qa_server_waits_for_install_and_preserves_shell_input() {
        let mut config = QaConfig {
            install_command: "printf 'installed\\n'".into(),
            dev_command: "printf '%s\\n' \"server's ready\"".into(),
            branch: "dev".into(),
            ..Default::default()
        };
        let run = |config: &QaConfig| {
            let command = server_command(config);
            std::process::Command::new(command.shell.unwrap())
                .args(["-c", &command.script])
                .output()
                .unwrap()
        };
        let output = run(&config);
        assert!(output.status.success());
        assert_eq!(output.stdout, b"installed\nserver's ready\n");
        config.install_command = "printf 'failed\\n'\nexit 17".into();
        let output = run(&config);
        assert_eq!(output.status.code(), Some(17));
        assert_eq!(output.stdout, b"failed\n");
        config.install_command.clear();
        assert_eq!(run(&config).stdout, b"server's ready\n");
    }
}
