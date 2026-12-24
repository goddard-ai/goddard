use std::sync::atomic::Ordering;

use anyhow::{Context as _, bail, ensure};
use serde_json::{Value, json};
use uuid::Uuid;
use waku_protocol::{Command, ResponsePayload, WorkspaceInspection};

use super::{JSON_OUTPUT, connect, flags, request_session_id};

pub(super) fn contract(path: &str) -> (Value, Value, String) {
    let (inputs, example) = match path {
        "workspace files" => (
            json!({"--glob":{"type":"path glob","optional":true},"--path":{"type":"workspace-relative path","optional":true}}),
            "workspace files --glob '*.rs'",
        ),
        "workspace grep" => (
            json!({"PATTERN":{"type":"regular expression","positional":true,"required":true},"--path":{"type":"workspace-relative path","optional":true}}),
            "workspace grep 'request_permission' --path crates",
        ),
        "workspace read" => (
            json!({"PATH":{"type":"workspace-relative file","positional":true,"required":true},"--lines":{"type":"inclusive 1-based START-END, up to 200 lines","optional":true,"default":"1-200"}}),
            "workspace read src/app.rs --lines 40-100",
        ),
        "workspace status" => (json!({}), "workspace status"),
        "workspace diff" => (
            json!({"--path":{"type":"workspace-relative path","optional":true}}),
            "workspace diff --path src/app.rs",
        ),
        _ => unreachable!("unknown workspace command {path}"),
    };
    (
        inputs,
        json!({"text":"Bounded workspace results. Partial output is marked.","json":{"text":"same result text","truncated":"whether the output or scan hit a limit"}}),
        format!("goddard-agent {example}"),
    )
}

pub(super) fn run(mut args: Vec<String>) -> anyhow::Result<()> {
    ensure!(!args.is_empty(), "run goddard-agent workspace --help");
    let action = args.remove(0);
    let operation = parse(&action, args)?;
    let response = connect()?.request(
        request_session_id(),
        Uuid::nil(),
        Command::AgentWorkspaceInspect { operation },
    )?;
    let ResponsePayload::AgentWorkspaceInspection { text, truncated } = response else {
        bail!("unexpected response: {response:?}");
    };
    if JSON_OUTPUT.load(Ordering::Relaxed) {
        std::println!("{}", json!({"text": text, "truncated": truncated}));
    } else {
        if !text.is_empty() {
            std::println!("{}", text.trim_end_matches('\n'));
        } else if !truncated {
            let message = match action.as_str() {
                "status" => "Working tree is clean.",
                "diff" => "No staged or unstaged changes matched.",
                "read" => "No lines in the requested range.",
                "files" => "No files matched.",
                "grep" => "No matches found.",
                _ => unreachable!(),
            };
            std::println!("{message}");
        }
        if truncated {
            std::println!("[Workspace output is partial. Narrow the path or line range.]");
        }
    }
    Ok(())
}

fn parse(action: &str, mut args: Vec<String>) -> anyhow::Result<WorkspaceInspection> {
    let (allowed, positional) = match action {
        "files" => (&["path", "glob"][..], false),
        "grep" => (&["path"][..], true),
        "read" => (&["lines"][..], true),
        "status" => (&[][..], false),
        "diff" => (&["path"][..], false),
        _ => bail!("unknown workspace command `{action}`; run goddard-agent workspace --help"),
    };
    let literal = args.iter().position(|arg| arg == "--").map(|index| {
        let literal = args.split_off(index + 1);
        args.pop();
        literal
    });
    let (mut positionals, mut opts) = flags(args, allowed, positional)?;
    positionals.extend(literal.into_iter().flatten());
    ensure!(
        positionals.len() == usize::from(positional),
        "run goddard-agent workspace {action} --help for the required arguments"
    );
    let path = opts.remove("path");
    Ok(match action {
        "files" => WorkspaceInspection::Files {
            glob: opts.remove("glob"),
            path,
        },
        "grep" => WorkspaceInspection::Grep {
            pattern: positionals.remove(0),
            path,
        },
        "read" => WorkspaceInspection::Read {
            path: positionals.remove(0),
            lines: opts
                .remove("lines")
                .map(|range| {
                    let (start, end) = range
                        .split_once('-')
                        .context("--lines requires START-END")?;
                    Ok::<_, anyhow::Error>([
                        start.parse().context("invalid start line")?,
                        end.parse().context("invalid end line")?,
                    ])
                })
                .transpose()?,
        },
        "status" => WorkspaceInspection::Status,
        "diff" => WorkspaceInspection::Diff { path },
        _ => unreachable!(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_commands_parse_without_shell_or_operation_payloads() {
        let args = |parts: &[&str]| parts.iter().map(|part| (*part).to_owned()).collect();
        assert!(matches!(
            parse("grep", args(&["--path", "src", "--", "--flag"])).unwrap(),
            WorkspaceInspection::Grep { pattern, path: Some(path) } if pattern == "--flag" && path == "src"
        ));
        assert!(matches!(
            parse("read", args(&["src/main.rs", "--lines", "40-100"])).unwrap(),
            WorkspaceInspection::Read {
                lines: Some([40, 100]),
                ..
            }
        ));
        assert!(parse("status", args(&["--path", "/outside"])).is_err());
        assert!(parse("read", args(&["src/main.rs", "--lines", "40"])).is_err());
    }
}
