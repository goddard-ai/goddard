//! Shell integration shared with daemon-owned terminals.

use std::path::Path;
pub use waku_exec::shell_integration::{ShellReport, parse_report, reports_command_begins};

pub fn install(shell: &Path) -> bool {
    waku_exec::shell_integration::install(
        shell,
        &crate::persistence::shell_integration_scripts_directory(),
    )
}
