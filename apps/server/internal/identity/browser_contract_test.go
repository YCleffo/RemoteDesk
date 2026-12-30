//go:build browserfixture

package identity

import (
	"encoding/json"
	"io"
	"os"
	"testing"
	"time"
)

// TestBrowserContract accepts only generated fixture descriptions over stdin.
// It exercises the production in-memory signaling store, without an HTTP
// listener, a database, a persistent fixture or a copy of SDP in test logs.
func TestBrowserContract(t *testing.T) {
	var sample struct {
		Scope         string `json:"scope"`
		Offer         string `json:"offer"`
		Answer        string `json:"answer"`
		RestartOffer  string `json:"restartOffer"`
		RestartAnswer string `json:"restartAnswer"`
		DesktopRights
		VideoSettings
		DirectOnly bool        `json:"directOnly"`
		Candidates []candidate `json:"candidates"`
	}
	decoder := json.NewDecoder(io.LimitReader(os.Stdin, 32768))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&sample) != nil || sample.Scope != "control" || !sample.Data.valid(sample.Scope) {
		t.Fatal("invalid fixture envelope")
	}
	if !validDesktopSDP(sample.Offer, sample.Scope, false, sample.Audio) {
		t.Fatal("browser offer rejected")
	}
	if !validDesktopSDP(sample.Answer, sample.Scope, true, sample.Audio) {
		t.Fatal("agent answer rejected")
	}
	if validDesktopSDP(sample.Offer, "view", false, sample.Audio) || validDesktopSDP(sample.Answer, "view", true, sample.Audio) {
		t.Fatal("control SDP accepted in a view-only session")
	}
	s := new(signalStore)
	g := Grant{ID: "synthetic", DeviceID: "fixture", Scope: sample.Scope, DesktopRights: sample.DesktopRights, DirectOnly: sample.DirectOnly, Expires: time.Now().Add(time.Minute)}
	s.discover(g.DeviceID, HostFeatures{DataVersion: 1, MediaVersion: 1, MonitorCount: 2})
	if s.createDesktop(g, "viewer", sample.Offer) != 201 {
		t.Fatal("offer rejected")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	browser := desktopUpdate{Candidates: sample.Candidates, VideoSettings: sample.VideoSettings}
	if !browser.valid(false) {
		t.Fatal("invalid browser candidates")
	}
	if pending, code := s.exchangeDesktop(g.ID, false, browser); code != 200 || pending.Phase != "awaiting-approval" || pending.DesktopRights != g.DesktopRights {
		t.Fatal("unexpected initial viewer state")
	}
	host := desktopUpdate{Answer: sample.Answer, DesktopRights: sample.DesktopRights, RestartCapable: true}
	if !host.valid(true) {
		t.Fatal("invalid answer envelope")
	}
	if response, code := s.exchangeDesktop(g.ID, true, host); code != 200 || response.Offer != sample.Offer || response.DirectOnly != sample.DirectOnly || response.VideoSettings != sample.VideoSettings || response.LeaseMillis <= 0 || len(response.Candidates) == 0 {
		t.Fatal("answer was not accepted by the store")
	}
	s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true})
	if response, code := s.exchangeDesktop(g.ID, false, desktopUpdate{}); code != 200 || response.Phase != "active" || response.DesktopRights != g.DesktopRights || response.Answer != sample.Answer {
		t.Fatal("viewer did not receive the approved answer")
	}
	if sample.RestartOffer != "" || sample.RestartAnswer != "" {
		if snap, code := s.exchangeDesktop(g.ID, false, desktopUpdate{ICEGeneration: 1, RestartSDP: sample.RestartOffer}); code != 200 || snap.Phase != "recovering" {
			t.Fatal("browser restart offer rejected")
		}
		if snap, code := s.exchangeDesktop(g.ID, true, desktopUpdate{ICEGeneration: 1, RestartSDP: sample.RestartAnswer}); code != 200 || snap.Offer != sample.RestartOffer {
			t.Fatal("host restart answer rejected")
		}
		s.exchangeDesktop(g.ID, true, desktopUpdate{ICEGeneration: 1, Connected: true})
		if snap, code := s.exchangeDesktop(g.ID, false, desktopUpdate{ICEGeneration: 1}); code != 200 || snap.Phase != "active" || snap.Answer != sample.RestartAnswer {
			t.Fatal("viewer did not receive the new answer")
		}
	}
}
