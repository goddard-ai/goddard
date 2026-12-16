package storage

import "testing"

func TestStoredSessionMetadataValidation(t *testing.T) {
	if decodeRuntimeCursor(`{"runtime_id":"bad","epoch":"bad","sequence":1}`) != nil {
		t.Fatal("accepted invalid cursor")
	}
	if decodeActivation(`{"generation":1}`) != nil {
		t.Fatal("accepted incomplete activation")
	}
	if decodePlanning(`{"planFile":"p","idea":"i","label":{"key":"k","args":{"name":null}}}`) != nil {
		t.Fatal("accepted null translation argument")
	}
	if decodePlanning(`{"planFile":"p","idea":"i","label":{"key":"k"}}`) == nil {
		t.Fatal("missing default args rejected")
	}
	if decodeWorkActivity(`{"at":1,"landed":true,"land_conflict":"future"}`) != nil {
		t.Fatal("accepted unknown conflict")
	}
	if decodeWorkActivity(`{"at":1,"landed":false}`) == nil {
		t.Fatal("valid activity rejected")
	}
}
