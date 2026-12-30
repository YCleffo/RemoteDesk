package identity

import (
	"strings"
	"testing"
	"time"
)

func TestDesktopRestart(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "restart", DeviceID: "host", Scope: "control", Expires: time.Now().Add(time.Minute), DirectOnly: true,
		DesktopRights: DesktopRights{Data: DataRights{Clipboard: true}, Monitors: 2}}
	s.discover(g.DeviceID, HostFeatures{DataVersion: 1, MediaVersion: 1, MonitorCount: 2})
	offer := desktopSDP(true)
	answer := strings.Replace(offer, "recvonly", "sendonly", 1)
	if s.createDesktop(g, "browser", offer) != 201 {
		t.Fatal("admission")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	send := func(agent bool, u desktopUpdate, expected int) desktopSnapshot {
		t.Helper()
		snap, code := s.exchangeDesktop(g.ID, agent, u)
		if code != expected {
			t.Fatalf("agent=%v generation=%d: status %d, want %d", agent, u.ICEGeneration, code, expected)
		}
		return snap
	}
	request := desktopUpdate{ICEGeneration: 1, RestartSDP: strings.ReplaceAll(offer, "synthetic", "new-ice")}
	response := desktopUpdate{ICEGeneration: 1, RestartSDP: strings.ReplaceAll(answer, "synthetic", "new-ice")}
	send(false, request, 409)
	if !send(true, desktopUpdate{}, 200).RestartCapable {
		t.Fatal("missing server capability")
	}
	send(true, desktopUpdate{Answer: answer, DesktopRights: g.DesktopRights, RestartCapable: true}, 200)
	send(false, request, 409)
	old := []candidate{{"candidate:old", "0", 0}}
	send(true, desktopUpdate{Connected: true, Candidates: old}, 200)
	send(false, desktopUpdate{Candidates: old, Monitor: 1}, 200)
	send(true, desktopUpdate{Monitor: 1}, 200)
	if snap := send(false, desktopUpdate{Monitor: 1}, 200); snap.Phase != "recovering" || !snap.RestartCapable {
		t.Fatal("stale active state")
	}
	request.Monitor, response.Monitor = 1, 1
	for _, bad := range []string{offer, strings.Replace(request.RestartSDP, "AA:", "BB:", 1),
		strings.Replace(request.RestartSDP, "recvonly", "sendonly", 1), request.RestartSDP + "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n"} {
		send(false, desktopUpdate{ICEGeneration: 1, RestartSDP: bad, Monitor: 1}, 409)
	}
	send(false, desktopUpdate{ICEGeneration: 2, RestartSDP: request.RestartSDP, Monitor: 1}, 409)
	send(false, desktopUpdate{ICEGeneration: 1, RestartSDP: request.RestartSDP, Monitor: 1, DesktopRights: g.DesktopRights}, 403)
	snap := send(false, request, 200)
	if snap.Answer != "" || len(snap.Candidates) != 0 || snap.ICEGeneration != 1 || snap.LeaseMillis <= 0 || snap.Phase != "recovering" {
		t.Fatal("old answer or lease")
	}
	send(false, request, 200)
	send(false, desktopUpdate{Monitor: 1, Candidates: old}, 409)
	host := send(true, desktopUpdate{Connected: true, Monitor: 1, Candidates: old}, 200)
	if host.Offer != request.RestartSDP || len(host.Candidates) != 0 || host.Phase == "active" || host.Monitor != 1 {
		t.Fatal("old poll crossed generation")
	}
	send(true, desktopUpdate{ICEGeneration: 1, Connected: true, Monitor: 1}, 409)
	send(true, desktopUpdate{ICEGeneration: 1, RestartSDP: answer, Monitor: 1}, 409)
	send(true, response, 200)
	send(true, response, 200)
	s.mu.Lock()
	s.items[g.ID].desktop.restart.until = time.Now().Add(8 * time.Second)
	s.mu.Unlock()
	send(false, desktopUpdate{ICEGeneration: 2, Monitor: 1, RestartSDP: strings.ReplaceAll(offer, "synthetic", "relay")}, 409)
	send(true, desktopUpdate{ICEGeneration: 1, Connected: true, Monitor: 1}, 200)
	send(true, response, 200)
	snap = send(false, desktopUpdate{ICEGeneration: 1, Monitor: 1}, 200)
	if snap.Phase != "active" || snap.Answer != response.RestartSDP || !snap.DirectOnly || snap.DesktopRights != g.DesktopRights || snap.Monitor != 1 {
		t.Fatal("session changed on restart")
	}
	s.mu.Lock()
	s.items[g.ID].desktop.negotiateBy = time.Now().Add(-time.Second)
	s.mu.Unlock()
	s.timerDesktop(g.ID)
	if send(true, desktopUpdate{ICEGeneration: 1, Connected: true, Monitor: 1}, 200).Offer != "" {
		t.Fatal("expired SDP retained")
	}
	send(false, desktopUpdate{ICEGeneration: 2, Monitor: 1, RestartSDP: strings.ReplaceAll(offer, "synthetic", "again")}, 200)
	s.dropParticipant("browser", false)
	send(true, desktopUpdate{ICEGeneration: 1, Monitor: 1}, 404)
	send(false, request, 404)
}

func TestDesktopLegacyApprovalDoesNotEnableRestart(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "legacy", DeviceID: "host", Scope: "view", Expires: time.Now().Add(time.Minute)}
	s.discover(g.DeviceID, HostFeatures{})
	offer := desktopSDP(false)
	if s.createDesktop(g, "login", offer) != 201 {
		t.Fatal("admission")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	answer := strings.Replace(offer, "recvonly", "sendonly", 1)
	if snap, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: answer, Connected: true}); code != 200 || snap.RestartCapable {
		t.Fatal("unexpected restart capability")
	}
	request := desktopUpdate{ICEGeneration: 1, RestartSDP: strings.ReplaceAll(offer, "synthetic", "new-ice")}
	if _, code := s.exchangeDesktop(g.ID, false, request); code != 409 {
		t.Fatal("legacy agent received a restart")
	}
	if snap, code := s.exchangeDesktop(g.ID, false, desktopUpdate{}); code != 200 || snap.Phase != "active" || snap.Answer != answer {
		t.Fatal("legacy session disrupted")
	}
}

func TestDesktopRestartFallbackCannotExtendDeadline(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "fallback", DeviceID: "host", Scope: "view", Expires: time.Now().Add(time.Minute)}
	offer := desktopSDP(false)
	answer := strings.Replace(offer, "recvonly", "sendonly", 1)
	s.discover(g.DeviceID, HostFeatures{})
	if s.createDesktop(g, "login", offer) != 201 {
		t.Fatal("admission")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	update := func(agent bool, u desktopUpdate, expected int) {
		t.Helper()
		if _, code := s.exchangeDesktop(g.ID, agent, u); code != expected {
			t.Fatalf("got %d, want %d", code, expected)
		}
	}
	update(true, desktopUpdate{Answer: answer, RestartCapable: true, Connected: true}, 200)
	first := desktopUpdate{ICEGeneration: 1, RestartSDP: strings.ReplaceAll(offer, "synthetic", "new-ice")}
	second := desktopUpdate{ICEGeneration: 2, RestartSDP: strings.ReplaceAll(offer, "synthetic", "relay")}
	update(false, first, 200)
	update(false, second, 409)
	update(true, desktopUpdate{ICEGeneration: 1, RestartSDP: strings.ReplaceAll(answer, "synthetic", "new-ice")}, 200)
	update(false, second, 409)
	s.mu.Lock()
	d := s.items[g.ID].desktop
	limit := time.Now().Add(time.Second)
	d.restart.until = limit
	s.mu.Unlock()
	update(false, second, 200)
	update(false, first, 409)
	update(false, second, 200)
	s.mu.Lock()
	unchanged := d.restart.until.Equal(limit)
	d.restart.until = time.Now().Add(-time.Millisecond)
	s.mu.Unlock()
	if !unchanged {
		t.Fatal("replayed offer extended recovery")
	}
	update(true, desktopUpdate{ICEGeneration: 1, Connected: true}, 404)
}
