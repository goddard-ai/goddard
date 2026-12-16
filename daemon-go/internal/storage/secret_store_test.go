package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

type fakeSecretKeychain struct {
	values map[string]string
	fail   bool
}

func (f *fakeSecretKeychain) read(_ context.Context, key string) (string, bool) {
	value, ok := f.values[key]
	return value, ok
}
func (f *fakeSecretKeychain) store(_ context.Context, key, value string) error {
	if f.fail {
		return errors.New("unavailable")
	}
	f.values[key] = value
	return nil
}
func (f *fakeSecretKeychain) remove(_ context.Context, key string) { delete(f.values, key) }

func TestSecretStorePrefersKeychainAndPreservesPrivateFallback(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	keychain := &fakeSecretKeychain{values: map[string]string{}, fail: true}
	store := &SecretStore{dir: filepath.Join(root, "secrets"), keychain: keychain}
	const key = "inference-typesafe"
	const initial = "fixture credential"
	if err := store.Store(ctx, key, initial); err != nil {
		t.Fatal(err)
	}
	value, ok := store.Read(ctx, key)
	if !ok || value != initial {
		t.Fatal("fallback was not read")
	}
	path := filepath.Join(root, "secrets", key+".secret")
	if runtime.GOOS != "windows" {
		for _, item := range []struct {
			path string
			mode os.FileMode
		}{{filepath.Join(root, "secrets"), 0700}, {path, 0600}} {
			info, err := os.Stat(item.path)
			if err != nil || info.Mode().Perm() != item.mode {
				t.Fatalf("permissions on %s: %v %v", item.path, info, err)
			}
		}
	}
	keychain.fail = false
	if err := store.Store(ctx, key, "updated fixture credential"); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("keychain write retained fallback")
	}
	value, ok = store.Read(ctx, key)
	if !ok || value != "updated fixture credential" {
		t.Fatal("keychain value not preferred")
	}
	// Old fallback data must not override the platform keychain.
	if err := os.WriteFile(path, []byte(initial), 0600); err != nil {
		t.Fatal(err)
	}
	value, ok = store.Read(ctx, key)
	if !ok || value != "updated fixture credential" {
		t.Fatal("fallback overrode keychain")
	}
	store.Remove(ctx, key)
	if _, ok = store.Read(ctx, key); ok {
		t.Fatal("credential survived removal")
	}
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("fallback survived removal")
	}
}

func TestSecretStoreRejectsInvalidKeysAndEmptyFiles(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	store := &SecretStore{dir: filepath.Join(root, "secrets")}
	for _, key := range []string{"", ".", "..", "../escape", `foo\\bar`, "a\x00b"} {
		if err := store.Store(ctx, key, "fixture"); err == nil {
			t.Fatalf("accepted key %q", key)
		}
		if _, ok := store.Read(ctx, key); ok {
			t.Fatalf("read invalid key %q", key)
		}
		store.Remove(ctx, key)
	}
	if err := store.Store(ctx, "empty", ""); err != nil {
		t.Fatal(err)
	}
	if _, ok := store.Read(ctx, "empty"); ok {
		t.Fatal("empty fallback was returned")
	}
	if err := os.WriteFile(filepath.Join(store.dir, "invalid.secret"), []byte{0xff}, 0600); err != nil {
		t.Fatal(err)
	}
	if _, ok := store.Read(ctx, "invalid"); ok {
		t.Fatal("invalid UTF-8 fallback was returned")
	}
}
