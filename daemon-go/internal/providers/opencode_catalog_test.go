package providers

import "testing"

func TestOpenCodeCatalogRejectsPartialMalformedResponses(t *testing.T) {
	validModel := `{"id":"m","modelID":"native","providerID":"p","name":"M","status":"active","enabled":true,"limit":{"context":100,"output":10}}`
	for _, response := range []string{`{"data":[` + validModel + `,{"id":"broken"}]}`, `{"data":[{"id":"m","modelID":"native","providerID":"p","name":"M","status":"active","enabled":true,"limit":{"context":100,"output":10},"variants":null}]}`} {
		if models, ok := ParseOpenCodeModels([]byte(response), nil); ok || len(models) != 0 {
			t.Fatalf("accepted malformed model catalog: %+v", models)
		}
	}
	for _, response := range []string{`{"data":[{"id":"build","name":"Build","mode":"primary","hidden":false},{"id":"bad"}]}`, `{"data":[{"id":"bad","name":"Bad","mode":"future","hidden":false}]}`} {
		if presets, ok := ParseOpenCodePresets([]byte(response)); ok || len(presets) != 0 {
			t.Fatalf("accepted malformed agent catalog: %+v", presets)
		}
	}
	if presets, ok := ParseOpenCodePresets([]byte(`{"data":[]}`)); !ok || presets == nil || len(presets) != 0 {
		t.Fatal("successful empty agent roster was not retained")
	}
}
