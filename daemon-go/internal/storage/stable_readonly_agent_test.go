package storage

import "testing"

func TestStableReadonlyAgentCommandClassification(t *testing.T) {
	for _, command := range []string{
		"goddard-agent read task --turn 3", "goddard-agent search 'retry logic'", "goddard-agent history search --text 'old work'", "goddard-agent map --text 'callers?'", "goddard-agent boss view outcomes", "goddard-agent boss projects resolve --name goddard", "goddard-agent memory scan 'auth'", "goddard-agent resource status", "goddard-agent command list", "goddard-agent boss employee --help", "'/Applications/Goddard Debug.app/goddard-agent' schema --all", "goddard-agent read a && goddard-agent boss roster", "goddard-agent read a;\ngoddard-agent resource status\n", "goddard-agent read a;", `goddard-agent boss chain --json '{"type":"show","chainId":"00000000-0000-0000-0000-000000000001"}'`,
	} {
		if !stableReadonlyAgentCommand(command) {
			t.Errorf("read rejected: %q", command)
		}
	}
	for _, command := range []string{
		"goddard-agent rename title", `goddard-agent boss chain --json '{"type":"control"}'`, "goddard-agent create --text hello", "goddard-agent memory summary --json '{}'", "goddard-agent boss script --text 'view()'", "goddard-agent command upsert --name test", "goddard-agent computer js --text foo", "goddard-agent resource run -- echo hi", "goddard-agent boss persona reset employee", "goddard-agent prompt task --text --help", "goddard-agent read a; touch /tmp/pwn", "goddard-agent read a && goddard-agent archive b", "goddard-agent read > file", "goddard-agent read $(touch /tmp/pwn)", "goddard-agent read \"`touch /tmp/pwn`\"", "goddard-agent read | sh", "echo goddard-agent read", "sh -c 'goddard-agent read'", "goddard-agent read &", "goddard-agent read 'unterminated", "", `goddard-agent boss chain --json '{"type":"show","type":"show","chainId":"00000000-0000-0000-0000-000000000001"}'`,
	} {
		if stableReadonlyAgentCommand(command) {
			t.Errorf("write or ambiguous command approved: %q", command)
		}
	}
}

func TestStableReadonlyAgentInputUsesExecutableArguments(t *testing.T) {
	for _, input := range []any{map[string]any{"input": map[string]any{"command": "goddard-agent read"}}, map[string]any{"rawArgs": `{"command":"goddard-agent read"}`}} {
		if !stableReadonlyAgentInput(input) {
			t.Fatalf("read input rejected: %+v", input)
		}
	}
	for _, input := range []any{map[string]any{"description": "goddard-agent read"}, map[string]any{"command": 42, "input": map[string]any{"command": "goddard-agent read"}}, map[string]any{"input": map[string]any{"command": "goddard-agent create --text x"}}} {
		if stableReadonlyAgentInput(input) {
			t.Fatalf("unsafe input approved: %+v", input)
		}
	}
}
