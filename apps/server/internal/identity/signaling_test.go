package identity

import (
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/pion/webrtc/v4"
)

func TestDiagnosticSDP(t *testing.T) {
	pc, err := webrtc.NewPeerConnection(webrtc.Configuration{})
	if err != nil {
		t.Fatal(err)
	}
	defer pc.Close()
	if _, err = pc.CreateDataChannel("diagnostic", nil); err != nil {
		t.Fatal(err)
	}
	offer, err := pc.CreateOffer(nil)
	if err != nil {
		t.Fatal(err)
	}
	if !validDiagnosticSDP(offer.SDP) {
		t.Fatal("Pion data-only SDP rejected")
	}
	if validDiagnosticSDP(strings.Replace(offer.SDP, "m=application", "m=video", 1)) {
		t.Fatal("media SDP accepted")
	}
	if validDiagnosticSDP("") || validDiagnosticSDP(strings.Repeat("x", maxSDP+1)) {
		t.Fatal("invalid SDP accepted")
	}
}
func TestSignalLifecycle(t *testing.T) {
	var s signalStore
	expiry := time.Now().Add(20 * time.Millisecond)
	if got := s.create("a", "offer", expiry); got != 201 {
		t.Fatal(got)
	}
	if got := s.create("a", "second", expiry); got != 409 {
		t.Fatal(got)
	}
	if got := s.answer("a", "answer"); got != 200 {
		t.Fatal(got)
	}
	if got := s.answer("a", "other"); got != 409 {
		t.Fatal(got)
	}
	if v, ok := s.get("a"); !ok || v.Answer != "answer" {
		t.Fatal("answer not retained")
	}
	time.Sleep(30 * time.Millisecond)
	if _, ok := s.get("a"); ok {
		t.Fatal("expired exchange retained")
	}
	if got := s.create("a", "late", expiry); got != 404 {
		t.Fatal(got)
	}
	if got := s.answer("missing", "answer"); got != 404 {
		t.Fatal(got)
	}
}

func TestClosedExchangeCannotBeReused(t *testing.T) {
	var s signalStore
	expiry := time.Now().Add(time.Second)
	if s.create("one", "offer", expiry) != 201 {
		t.Fatal("create")
	}
	if s.close("one", expiry) != 204 {
		t.Fatal("close")
	}
	if _, ok := s.get("one"); ok {
		t.Fatal("closed exchange exposed")
	}
	if !s.closed("one") {
		t.Fatal("tombstone missing")
	}
	if s.create("one", "new offer", expiry) != 409 {
		t.Fatal("closed grant reused")
	}
	if s.answer("one", "answer") != 404 {
		t.Fatal("late answer accepted")
	}
}

func TestCancelBeforeOffer(t *testing.T) {
	var s signalStore
	expiry := time.Now().Add(time.Second)
	if s.close("pending", expiry) != 204 || !s.closed("pending") {
		t.Fatal("pending cancellation not retained")
	}
	if s.create("pending", "late", expiry) != 409 || s.answer("pending", "late") != 404 {
		t.Fatal("late exchange accepted")
	}
	if s.close("pending", expiry) != 204 {
		t.Fatal("repeated cancellation failed")
	}
	if s.close("expired", time.Now().Add(-time.Second)) != 404 {
		t.Fatal("expired cancellation accepted")
	}
}

func TestCancellationCapacity(t *testing.T) {
	var s signalStore
	expiry := time.Now().Add(time.Second)
	for i := 0; i < maxSignals; i++ {
		id := fmt.Sprint(i)
		if s.close(id, expiry) != 204 {
			t.Fatal("capacity")
		}
	}
	if s.close("extra", expiry) != 429 || s.create("extra", "offer", expiry) != 429 {
		t.Fatal("bounded capacity not enforced")
	}
	if s.close("0", expiry) != 204 {
		t.Fatal("existing cancellation blocked by capacity")
	}
}
