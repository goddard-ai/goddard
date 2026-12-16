package integrations

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestCatalogSnapshotsUseFirstConfiguredAndDoNotExposeSecrets(t *testing.T) {
	raw := []byte(`{"integrations":[{"id":"github","variantId":"first","auth":"connected"},{"id":"github","variantId":"second","auth":"ready"},{"id":"unknown","variantId":"hidden","auth":"ready"}],"integrations_proxy_token":"synthetic-secret","mcp_servers":[{"headers":{"Authorization":"synthetic-upstream"}}]}`)
	snapshots, err := CatalogSnapshots(raw)
	if err != nil {
		t.Fatal(err)
	}
	if len(snapshots) != 11 || snapshots[1].ID != "github" || snapshots[1].Configured == nil || snapshots[1].Configured.VariantID != "first" {
		t.Fatal("configured integration selection differs")
	}
	encoded, err := json.Marshal(snapshots)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(encoded), "synthetic-secret") || strings.Contains(string(encoded), "synthetic-upstream") || strings.Contains(string(encoded), "https://") {
		t.Fatal("catalog exposed integration credentials or upstream URLs")
	}
	snapshots[0].Variants[0].Label = "changed"
	next, err := CatalogSnapshots(raw)
	if err != nil || next[0].Variants[0].Label == "changed" {
		t.Fatal("catalog mutation affected future response")
	}
}
