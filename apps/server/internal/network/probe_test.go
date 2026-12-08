package network

import (
	"context"
	"testing"
	"time"

	"github.com/pion/webrtc/v4"
)

func TestDirect(t *testing.T) {
	r, err := Run(context.Background(), webrtc.Configuration{}, webrtc.Configuration{})
	if err != nil {
		t.Fatal(err)
	}
	if r.Local != "host" || r.Remote != "host" {
		t.Fatalf("expected host pair, got %+v", r)
	}
}
func TestTurnCredential(t *testing.T) {
	u, p := TurnCredential("test-secret", "probe", time.Unix(2000000000, 0))
	if u != "2000000000:probe" || len(p) != 28 {
		t.Fatal("unexpected credential format")
	}
	_, p2 := TurnCredential("other", "probe", time.Unix(2000000000, 0))
	if p == p2 {
		t.Fatal("credential not bound to secret")
	}
}
