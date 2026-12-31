package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

type computerPermissions struct {
	ScreenRecording *bool `json:"screenRecording"`
	Accessibility   *bool `json:"accessibility"`
}

func (b *CandidateSettingsBackend) probeComputerPermissions(ctx context.Context, command json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(command, "type", "prompt")
	if err != nil {
		return nil, err
	}
	var prompt *bool
	if json.Unmarshal(fields["prompt"], &prompt) != nil || prompt == nil {
		return nil, errors.New("invalid computer permissions prompt")
	}
	var settings struct {
		Enabled bool `json:"computer_use_experiment_enabled"`
	}
	if b.Read != nil {
		raw, err := b.Read()
		if err != nil {
			return nil, err
		}
		if err = json.Unmarshal(raw, &settings); err != nil {
			return nil, err
		}
	}
	if !settings.Enabled {
		return nil, errors.New("Goddard Computer Use is not enabled in this daemon's settings")
	}
	if runtime.GOOS != "darwin" {
		return nil, errors.New("Use Cua Driver check_permissions to inspect this desktop's capture and input capabilities")
	}
	app := os.Getenv("GODDARD_APP_EXECUTABLE")
	if app == "" {
		app, err = os.Executable()
		if err != nil {
			return nil, err
		}
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return nil, err
	}
	helper, err := installComputerHelper(ctx, app, filepath.Join(home, "Library", "Application Support", "Goddard"))
	if err != nil {
		return nil, err
	}
	return runComputerProbe(ctx, helper, *prompt)
}

const helperFingerprint = "Contents/Resources/.goddard-helper-fingerprint"

var helperInstallMu sync.Mutex

// Keep the bundle's signed identity and stable, fingerprint-specific TCC path.
// A previous runtime stage survives replacement of the desktop application.
func installComputerHelper(ctx context.Context, app, root string) (string, error) {
	helperInstallMu.Lock()
	defer helperInstallMu.Unlock()
	name := filepath.Base(app) + " Computer Use"
	bundle := name + ".app"
	source := filepath.Join(filepath.Dir(filepath.Dir(app)), "Helpers", bundle)
	if info, err := os.Stat(source); err != nil || !info.IsDir() {
		source = filepath.Join(root, "Runtime", bundle)
		if info, err = os.Stat(source); err != nil || !info.IsDir() {
			return "", errors.New("Computer Use helper is missing from this Goddard build")
		}
	}
	fingerprint, err := os.ReadFile(filepath.Join(source, helperFingerprint))
	if err != nil {
		return "", errors.New("Computer Use helper has no build fingerprint")
	}
	key := strings.TrimSpace(string(fingerprint))
	if key == "" || key == "." || key == ".." || strings.IndexFunc(key, func(r rune) bool {
		return !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || strings.ContainsRune("._-", r))
	}) >= 0 {
		return "", errors.New("Computer Use helper fingerprint is invalid")
	}
	stage := filepath.Join(root, "Runtime")
	if source != filepath.Join(stage, bundle) {
		// Staging is best effort. The packaged copy is still usable on failure.
		if err := copyComputerBundle(ctx, source, stage, bundle, fingerprint); err == nil {
			source = filepath.Join(stage, bundle)
		}
	}
	installs := filepath.Join(root, "Computer Use")
	version := filepath.Join(installs, key)
	if err := copyComputerBundle(ctx, source, version, bundle, fingerprint); err != nil {
		return "", err
	}
	pruneComputerBundles(installs, key)
	return filepath.Join(version, bundle, "Contents", "MacOS", name), nil
}

func pruneComputerBundles(root, current string) {
	entries, _ := os.ReadDir(root)
	for _, entry := range entries {
		if !entry.IsDir() || entry.Name() == current || strings.HasPrefix(entry.Name(), ".") {
			continue
		}
		path := filepath.Join(root, entry.Name())
		if strings.HasSuffix(entry.Name(), " Computer Use.app") {
			if !computerBundleBusy(path) {
				_ = os.RemoveAll(path)
			}
			continue
		}
		children, _ := os.ReadDir(path)
		for _, child := range children {
			if !child.IsDir() || !strings.HasSuffix(child.Name(), " Computer Use.app") || strings.HasPrefix(child.Name(), ".") {
				continue
			}
			bundle := filepath.Join(path, child.Name())
			if !computerBundleBusy(bundle) {
				_ = os.RemoveAll(bundle)
				_ = os.Remove(path) // only remove an empty version directory
			}
		}
	}
}

func copyComputerBundle(ctx context.Context, source, version, bundle string, fingerprint []byte) error {
	destination := filepath.Join(version, bundle)
	matches := func() bool {
		installed, err := os.ReadFile(filepath.Join(destination, helperFingerprint))
		return err == nil && bytes.Equal(installed, fingerprint)
	}
	if !matches() {
		if err := os.MkdirAll(version, 0700); err != nil {
			return err
		}
		tmp, err := os.MkdirTemp(version, ".install-")
		if err != nil {
			return err
		}
		defer os.RemoveAll(tmp)
		staged := filepath.Join(tmp, bundle)
		if err = subprocess.Run(ctx, exec.CommandContext(ctx, "/usr/bin/ditto", source, staged), "ditto"); err != nil {
			return fmt.Errorf("could not copy Computer Use helper: %w", err)
		}
		if copied, err := os.ReadFile(filepath.Join(staged, helperFingerprint)); err != nil || !bytes.Equal(fingerprint, copied) {
			return errors.New("Computer Use helper changed during installation")
		}
		if err = os.Rename(staged, destination); err != nil && !matches() {
			if computerBundleBusy(destination) {
				return fmt.Errorf("the Computer Use helper at %s is in use", destination)
			}
			if err = swapComputerBundle(staged, destination); err != nil {
				return fmt.Errorf("could not install Computer Use helper: %w", err)
			}
		}
	}
	return nil
}

type helperOutput struct {
	limit    int
	buf      bytes.Buffer
	overflow bool
}

func (w *helperOutput) Write(p []byte) (int, error) {
	limit := w.limit
	if limit == 0 {
		limit = 24 * 1024 * 1024
	}
	if len(p) > limit-w.buf.Len() {
		w.overflow = true
		return len(p), nil
	}
	return w.buf.Write(p)
}

func runComputerProbe(ctx context.Context, helper string, prompt bool) (json.RawMessage, error) {
	mode, operation := "status", "status"
	if prompt {
		mode, operation = "request-permissions", "requestPermissions"
	}
	cmd := exec.CommandContext(ctx, helper, mode)
	cmd.Env = []string{"PATH=/usr/bin:/bin:/usr/sbin:/sbin"}
	for _, key := range []string{"HOME", "TMPDIR", "USER", "LOGNAME", "LANG", "LC_ALL", "__CF_USER_TEXT_ENCODING"} {
		if value, ok := os.LookupEnv(key); ok {
			cmd.Env = append(cmd.Env, key+"="+value)
		}
	}
	cmd.WaitDelay = 2 * time.Second
	cmd.Stdin = strings.NewReader(`{"operation":"` + operation + `"}`)
	var stdout, stderr helperOutput
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := subprocess.Run(ctx, cmd, "computer:permissions")
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	if stdout.overflow || stderr.overflow {
		return nil, errors.New("computer-use helper returned too much data")
	}
	if err != nil {
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			return nil, fmt.Errorf("computer-use helper failed: %s", strings.TrimSpace(stderr.buf.String()))
		}
		return nil, fmt.Errorf("failed to start %s: %w", helper, err)
	}
	var response struct {
		Success     *bool                `json:"success"`
		Error       *string              `json:"error"`
		Permissions *computerPermissions `json:"permissions"`
	}
	if json.Unmarshal(stdout.buf.Bytes(), &response) != nil || response.Success == nil || response.Permissions != nil && (response.Permissions.ScreenRecording == nil || response.Permissions.Accessibility == nil) {
		return nil, errors.New("computer-use helper returned invalid JSON")
	}
	if !*response.Success {
		if response.Error != nil {
			return nil, errors.New(*response.Error)
		}
		return nil, errors.New(localization.Translate("computer_use.permission_check_failed"))
	}
	if response.Permissions == nil {
		response.Permissions = &computerPermissions{new(bool), new(bool)}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "computerPermissions", "permissions": response.Permissions}})
}
