package identity

import (
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestInstallationAndBrowserProofBounds(t *testing.T) {
	if !validInstallation(strings.Repeat("a1", 32)) || validInstallation(strings.Repeat("A", 64)) || validInstallation(strings.Repeat("9", 63)) {
		t.Fatal("installation identifiers must be exactly 32 bytes in lowercase hex")
	}
	s := new(browserProofStore)
	now := time.Now()
	if !s.put("first", "device", now) || s.take("first", now) != "device" || s.take("first", now) != "" {
		t.Fatal("proof must be returned and consumed once")
	}
	for i := 0; i < 256; i++ {
		if !s.put(strconv.Itoa(i), "device", now) {
			t.Fatalf("proof %d rejected", i)
		}
	}
	if s.put("overflow", "device", now) {
		t.Fatal("unbounded proof store")
	}
	if s.take("0", now.Add(time.Minute)) != "" {
		t.Fatal("expired proof accepted")
	}
	if !s.put("again", "device", now.Add(time.Minute)) || len(s.items) != 1 {
		t.Fatal("expired proofs were not cleared")
	}
}
