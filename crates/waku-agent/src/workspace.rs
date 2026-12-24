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

/// Serve the same scoped workspace queries over Codex's MCP subprocess.
pub(super) fn serve_mcp() -> anyhow::Result<()> {
    use std::io::{BufRead as _, Read as _, Write as _};

    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut line = String::new();
    loop {
        line.clear();
        if (&mut input).take(64 * 1024).read_line(&mut line)? == 0 {
            return Ok(());
        }
        ensure!(line.ends_with('\n'), "oversized or incomplete MCP request");
        let request: Value = serde_json::from_str(&line)?;
        let Some(id) = request.get("id") else { continue; };
        let response = match request["method"].as_str() {
            Some("initialize") => json!({"result": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "goddard_workspace", "version": env!("CARGO_PKG_VERSION")}
            }}),
            Some("ping") => json!({"result": {}}),
            Some("tools/list") => json!({"result": {"tools": [{
                "name": "inspect",
                "description": "Read or inspect the assigned worktree. Paths are relative to it. For read, lines are an optional pair of inclusive 1-based line numbers.",
                "inputSchema": {"type":"object", "required":["type"], "additionalProperties":false,
                    "properties": {
                        "type":{"type":"string","enum":["files","grep","read","status","diff"]},
                        "path":{"type":"string"}, "glob":{"type":"string"}, "pattern":{"type":"string"},
                        "lines":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"integer","minimum":1}}
                    }
                },
                "annotations": {"readOnlyHint": true}
            }]}}),
            Some("tools/call") if request["params"]["name"] == "inspect" => {
                let read = (|| -> anyhow::Result<String> {
                    let operation = serde_json::from_value(request["params"]["arguments"].clone())?;
                    let response = connect()?.request(
                        request_session_id(), Uuid::nil(), Command::AgentWorkspaceInspect { operation },
                    )?;
                    let ResponsePayload::AgentWorkspaceInspection { mut text, truncated } = response else {
                        bail!("unexpected workspace inspection response");
                    };
                    if truncated {
                        text.push_str("\n[Workspace output is partial. Narrow the path or line range.]");
                    }
                    Ok(text)
                })();
                let (text, is_error) = match read {
                    Ok(text) => (text, false),
                    Err(error) => (error.to_string(), true),
                };
                json!({"result":{"content":[{"type":"text","text":text}], "isError":is_error}})
            }
            Some("tools/call") => json!({"error":{"code":-32602,"message":"Unknown workspace tool"}}),
            _ => json!({"error":{"code":-32601,"message":"Method not found"}}),
        };
        let mut response = response.as_object().unwrap().clone();
        response.insert("jsonrpc".into(), json!("2.0"));
        response.insert("id".into(), id.clone());
        serde_json::to_writer(&mut output, &response)?;
        writeln!(output)?;
        output.flush()?;
    }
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
