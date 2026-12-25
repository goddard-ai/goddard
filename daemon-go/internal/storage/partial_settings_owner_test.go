package storage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestAgentPromptSettingsFenceConcurrentRevocation(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, &SecretStore{dir: filepath.Join(root, "secrets")}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"agent_tools_enabled":true}`), nil); err != nil {
		t.Fatal(err)
	}
	entered, release, finished := make(chan struct{}), make(chan struct{}), make(chan error, 1)
	go func() {
		finished <- owner.withAgentPromptTools(func() error {
			close(entered)
			<-release
			return nil
		})
	}()
	<-entered
	revoking, revoked := make(chan struct{}), make(chan error, 1)
	go func() {
		close(revoking)
		revoked <- owner.Replace(ctx, []byte(`{"agent_tools_enabled":false}`), nil)
	}()
	<-revoking
	select {
	case err := <-revoked:
		close(release)
		t.Fatalf("revocation overtook an admission: %v", err)
	case <-time.After(25 * time.Millisecond):
	}
	close(release)
	if err := <-finished; err != nil {
		t.Fatal(err)
	}
	if err := <-revoked; err != nil {
		t.Fatal(err)
	}
	if err := owner.withAgentPromptTools(func() error { t.Fatal("revoked tools admitted prompt"); return nil }); err == nil {
		t.Fatal("revoked agent tools remained enabled")
	}
}

func TestPartialSettingsOwnerAbsorbsLegacyBeforePublishing(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	current := filepath.Join(root, "settings.json")
	legacy := filepath.Join(root, "legacy.json")
	source := []byte(`{"inference":{"typeSafe":{"apiKey":"synthetic-key"}},"eval":{"backend":"cloudflare","cloudflareApiToken":"synthetic-token","cloudflareAccountId":"synthetic-account"},"future":{"preserve":true}}`)
	if err := os.WriteFile(legacy, source, 0600); err != nil {
		t.Fatal(err)
	}
	secrets := &SecretStore{dir: filepath.Join(root, "secrets")}
	owner, err := OpenPartialSettingsOwner(ctx, current, []string{legacy}, PartialDaemonSettingsCodec{Development: true}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	snapshot := owner.Get()
	disk, err := os.ReadFile(current)
	if err != nil {
		t.Fatal(err)
	}
	for _, data := range [][]byte{snapshot, disk} {
		if strings.Contains(string(data), "synthetic-key") || strings.Contains(string(data), "synthetic-token") || strings.Contains(string(data), "apiKey") || strings.Contains(string(data), "ApiToken") {
			t.Fatal("staged credential leaked")
		}
		var doc struct {
			Inference map[string]InferenceProviderSettings `json:"inference"`
			Future    map[string]bool                      `json:"future"`
		}
		if json.Unmarshal(data, &doc) != nil || !doc.Inference["typeSafe"].CredentialConfigured || !doc.Inference["cloudflare"].CredentialConfigured || doc.Inference["cloudflare"].Config["account_id"] != "synthetic-account" || !doc.Future["preserve"] {
			t.Fatal("invalid migrated settings")
		}
	}
	if raw, err := os.ReadFile(legacy); err != nil || string(raw) != string(source) {
		t.Fatal("legacy source was changed")
	}
	if value, ok := secrets.Read(ctx, "inference.typesafe"); !ok || value != "synthetic-key" {
		t.Fatal("key was not migrated")
	}
}

func TestPartialSettingsOwnerSerializesSecretsSnapshotsAndNotifications(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	secrets := &SecretStore{dir: filepath.Join(root, "secrets")}
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	events := make(chan []byte, 20)
	errs := make(chan error, 20)
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			raw := []byte(fmt.Sprintf(`{"qa_branch":"fixture-%d","inference":{"typeSafe":{"apiKey":"fixture-%d"}}}`, i, i))
			errs <- owner.Replace(ctx, raw, func(safe []byte) { events <- safe })
		}(i)
	}
	wg.Wait()
	close(errs)
	close(events)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	var last []byte
	for event := range events {
		if strings.Contains(string(event), "apiKey") {
			t.Fatal("notification contained staged credential")
		}
		last = event
	}
	var doc struct {
		Branch    string                               `json:"qa_branch"`
		Inference map[string]InferenceProviderSettings `json:"inference"`
	}
	if json.Unmarshal(last, &doc) != nil || !doc.Inference["typeSafe"].CredentialConfigured {
		t.Fatal("invalid notification")
	}
	secret, ok := secrets.Read(ctx, "inference.typesafe")
	if !ok || secret != doc.Branch {
		t.Fatal("last settings and credential were reordered")
	}
	var latest struct {
		Branch string `json:"qa_branch"`
	}
	if json.Unmarshal(owner.Get(), &latest) != nil || latest.Branch != doc.Branch {
		t.Fatal("notification and committed snapshot differ")
	}
}

func TestPartialSettingsOwnerFencesUnsupportedAndFailedWrites(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	secrets := &SecretStore{dir: filepath.Join(root, "secrets")}
	owner, err := OpenPartialSettingsOwner(ctx, path, nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"qa_branch":"before"}`), nil); err != nil {
		t.Fatal(err)
	}
	before := owner.Get()
	unsupported := []byte(`{"inference":{"typeSafe":{"apiKey":"fixture-unsupported"}},"provider_binary_overrides":{"openCode":"a","openCode2":"b"}}`)
	notified := false
	if err = owner.Replace(ctx, unsupported, func([]byte) { notified = true }); !errors.Is(err, ErrSettingsUnsupported) || notified {
		t.Fatalf("unsupported update: %v", err)
	}
	if _, ok := secrets.Read(ctx, "inference.typesafe"); ok {
		t.Fatal("unsupported update touched credentials")
	}
	if err = os.Mkdir(filepath.Join(root, "settings.json.tmp"), 0700); err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"qa_branch":"after","inference":{"typeSafe":{"apiKey":"fixture-failed-write"}}}`), func([]byte) { notified = true }); err == nil || notified {
		t.Fatal("failed persistence published settings")
	}
	if string(owner.Get()) != string(before) {
		t.Fatal("failed persistence changed snapshot")
	}
	if value, ok := secrets.Read(ctx, "inference.typesafe"); !ok || value != "fixture-failed-write" {
		t.Fatal("failed write did not preserve Rust secret-store ordering")
	}
}

func TestPartialSettingsOwnerOpenDoesNotTouchUnsupportedCredentials(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	source := []byte(`{"inference":{"typeSafe":{"apiKey":"fixture-not-stored"}},"provider_binary_overrides":{"openCode":"a","openCode2":"b"}}`)
	if err := os.WriteFile(path, source, 0600); err != nil {
		t.Fatal(err)
	}
	secrets := &SecretStore{dir: filepath.Join(root, "secrets")}
	if _, err := OpenPartialSettingsOwner(ctx, path, nil, PartialDaemonSettingsCodec{}, secrets, nil); !errors.Is(err, ErrSettingsUnsupported) {
		t.Fatalf("open: %v", err)
	}
	if _, ok := secrets.Read(ctx, "inference.typesafe"); ok {
		t.Fatal("unsupported open touched credentials")
	}
	if after, err := os.ReadFile(path); err != nil || string(after) != string(source) {
		t.Fatal("unsupported settings were changed")
	}
	backups, _ := filepath.Glob(filepath.Join(root, "settings.json.corrupt-*"))
	if len(backups) != 0 {
		t.Fatal("unsupported settings were quarantined")
	}
}
