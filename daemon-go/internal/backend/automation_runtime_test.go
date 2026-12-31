package backend

import (
	"context"
	"errors"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestAutomationRejectsUnavailableProviderBeforeWorkspaceCreation(t *testing.T) {
	for _, workspace := range []string{"local", "worktree"} {
		for _, failure := range []string{"adapter", "binary"} {
			t.Run(workspace+"/"+failure, func(t *testing.T) {
				run := storage.ExistingAutomationRun{
					StoredAutomationRun: storage.StoredAutomationRun{SessionID: "40000000-0000-4000-8000-000000000001"}, Workspace: workspace,
					Provider: "droid", ProjectPath: t.TempDir() + "/missing",
				}
				unavailable := errors.New("provider unavailable")
				b := StableRuntimeBackend{Start: &StableStartConfig{ValidateLaunch: func(provider string) error {
					if provider != run.Provider {
						t.Fatalf("validated %q", provider)
					}
					if failure == "adapter" {
						return unavailable
					}
					return nil
				}}}
				err := b.DispatchExistingAutomation(context.Background(), run, func(_ context.Context, provider string) (string, error) {
					if failure != "binary" || provider != run.Provider {
						t.Fatalf("unexpected binary lookup for %q", provider)
					}
					return "", unavailable
				})
				if !errors.Is(err, unavailable) {
					t.Fatalf("expected provider rejection before project lookup, got %v", err)
				}
			})
		}
	}
}
