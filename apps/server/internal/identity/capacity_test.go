package identity

import (
	"context"
	"fmt"
	"strings"
	"testing"
	"time"

	"golang.org/x/time/rate"
)

func TestDesktopCapacityAndIndexes(t *testing.T) {
	var s signalStore
	defer func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		for _, v := range s.items {
			v.timer.Stop()
		}
	}()
	expires := time.Now().Add(time.Minute)
	for i := range maxSignals {
		if s.create(fmt.Sprintf("diag-%d", i), "offer", expires) != 201 {
			t.Fatal("diagnostic cap")
		}
	}
	if s.create("extra", "offer", expires) != 429 {
		t.Fatal("missing diagnostic cap")
	}
	offer := desktopSDP(true)
	create := func(i int, login string) int {
		id := fmt.Sprint(i)
		s.discover(id, HostFeatures{})
		return s.createDesktop(Grant{ID: id, DeviceID: id, Scope: "view", Expires: expires}, login, offer)
	}
	for i := range maxDesktops {
		if code := create(i, fmt.Sprint(i/4)); code != 201 {
			t.Fatalf("session %d: %d", i, code)
		}
	}
	if create(maxDesktops, "spare") != 429 {
		t.Fatal("missing desktop cap")
	}
	s.dropParticipant("0", true)
	if create(maxDesktops, "1") != 429 {
		t.Fatal("per login cap")
	}
	if create(maxDesktops, "0") != 201 {
		t.Fatal("slot not released")
	}
	s.dropParticipant("0", false)
	s.mu.Lock()
	defer s.mu.Unlock()
	if len(s.byDevice) != maxDesktops-4 || s.byLogin["0"] != nil || len(s.items) != maxSignals+maxDesktops-4 {
		t.Fatal("index cleanup")
	}
}

func TestPresenceBoundDuringPendingConsent(t *testing.T) {
	var s signalStore
	features := HostFeatures{MediaVersion: 1}
	s.discover("pending", features)
	defer s.dropDesktop("id")
	if s.createDesktop(Grant{ID: "id", DeviceID: "pending", Scope: "view", Expires: time.Now().Add(time.Minute)}, "login", desktopSDP(false)) != 201 {
		t.Fatal("create")
	}
	s.mu.Lock()
	s.presence["pending"] = hostPresence{time.Now().Add(-time.Second), features}
	for i := range maxHosts - 1 {
		s.presence[fmt.Sprint(i)] = hostPresence{time.Now().Add(time.Minute), features}
	}
	s.nextPresenceSweep = time.Time{}
	s.mu.Unlock()
	s.discover("new", features)
	if online, _ := s.desktopPresence("pending"); online {
		t.Fatal("expired presence")
	}
	if _, code := s.exchangeDesktop("id", true, desktopUpdate{Answer: "answer"}); code != 200 {
		t.Fatal("answer")
	}
	if online, f := s.desktopPresence("pending"); !online || f != features {
		t.Fatal("lost host features")
	}
	if online, _ := s.desktopPresence("new"); online {
		t.Fatal("over capacity")
	}
}

func TestDesktopSteadyPoll(t *testing.T) {
	var s signalStore
	s.discover("device", HostFeatures{})
	defer s.dropDesktop("id")
	if s.createDesktop(Grant{ID: "id", DeviceID: "device", Scope: "view", Expires: time.Now().Add(time.Minute)}, "login", desktopSDP(false)) != 201 {
		t.Fatal("create")
	}
	if _, code := s.exchangeDesktop("id", true, desktopUpdate{Answer: "answer"}); code != 200 {
		t.Fatal("answer")
	}
	check := func(connected bool, delay int) {
		t.Helper()
		snap, code := s.exchangeDesktop("id", true, desktopUpdate{Connected: connected})
		if code != 200 || snap.PollAfterMillis != delay {
			t.Fatalf("poll %d, code %d", snap.PollAfterMillis, code)
		}
	}
	check(true, 0)
	s.mu.Lock()
	d := s.items["id"].desktop
	d.steadyAfter = time.Now().Add(-time.Second)
	s.mu.Unlock()
	check(true, 1100)
	if snap, code := s.exchangeDesktop("id", false, desktopUpdate{Candidates: []candidate{{Candidate: "candidate:1"}}}); code != 200 || snap.PollAfterMillis != 0 {
		t.Fatal("new ICE candidate must restore fast polls")
	}
	check(true, 0)
	s.mu.Lock()
	d.steadyAfter = time.Now().Add(-time.Second)
	d.browserBy = time.Now().Add(3 * time.Second)
	s.mu.Unlock()
	check(true, 0)
	check(false, 0)
}

func TestLoginLimitsIsolateAndForget(t *testing.T) {
	var l loginLimits
	now := time.Now()
	global := rate.NewLimiter(1, 6)
	for range 5 {
		if !l.allow("a", now, global) {
			t.Fatal("early throttle")
		}
	}
	if l.allow("a", now, global) || !l.allow("b", now, global) || l.allow("c", now, global) {
		t.Fatal("shared budget")
	}
	if !l.allow("a", now.Add(5*time.Second), global) || !l.allow("d", now.Add(2*time.Minute), global) || len(l.entries) != 1 {
		t.Fatal("refill or cleanup")
	}
}

func TestRelayGroups(t *testing.T) {
	secret := strings.Repeat("a", 32)
	a := "turn:a.test:3478,turns:a.test:5349"
	b := "turn:b.test:3478,turns:b.test:5349"
	c, err := ParseDesktopICE("", a+";"+b, secret)
	if err != nil {
		t.Fatal(err)
	}
	seen := map[string]bool{}
	for i := range 100 {
		id := fmt.Sprint(i)
		viewer, agent := c.servers(id, false, time.Now()), c.servers(id, true, time.Now())
		if len(viewer) != 1 || len(agent) != 1 || len(viewer[0].URLs) != 2 || len(agent[0].URLs) != 1 || agent[0].URLs[0] != viewer[0].URLs[0] {
			t.Fatal("relay group mismatch")
		}
		seen[agent[0].URLs[0]] = true
	}
	if len(seen) != 2 {
		t.Fatal("distribution")
	}
	for _, raw := range []string{a + ";", a + ";turns:b.test:5349", strings.Repeat(a+";", 16) + a} {
		if _, err := ParseDesktopICE("", raw, secret); err == nil {
			t.Fatal("invalid relay group")
		}
	}
	api := API{desktopICE: c}
	if api.MonitorRelay(context.Background(), "eth0", "1000") == nil {
		t.Fatal("cannot observe multiple relays through a single link")
	}
}

func TestLinkPressure(t *testing.T) {
	s := linkSample{at: time.Now()}
	m := relayMeter{previous: s}
	step := func(use, want uint32) {
		t.Helper()
		s.at = s.at.Add(2 * time.Second)
		s.tx += uint64(use) * 2500000
		s.rx = s.tx
		pct, level, valid := m.observe(s, 1000)
		if !valid || pct != use || level != want {
			t.Fatalf("use=%d level=%d want=%d", pct, level, want)
		}
	}
	step(95, 0)
	step(50, 0)
	step(80, 0)
	step(93, 0)
	step(80, 1)
	for range 2 {
		step(92, 1)
	}
	step(92, 2)
	for range 4 {
		step(75, 2)
	}
	step(75, 1)
	for range 4 {
		step(60, 1)
	}
	step(60, 0)
	for range 3 {
		s.at = s.at.Add(2 * time.Second)
		s.tx += 250000000
		m.observe(s, 1000)
	}
	s.tx = 0
	s.at = s.at.Add(2 * time.Second)
	if _, level, ok := m.observe(s, 1000); ok || level != 0 {
		t.Fatal("counter reset")
	}
}

func TestRelayCounterDirectories(t *testing.T) {
	for input, want := range map[string]string{
		"eth0":          "/sys/class/net/eth0/statistics",
		"host:enp1s0.2": "/run/relay/enp1s0.2",
	} {
		if got, err := linkDirectory(input); err != nil || got != want {
			t.Fatalf("linkDirectory(%q) = %q, %v", input, got, err)
		}
	}
	for _, input := range []string{"", "host:", "host:../etc", "host:..", "host:host:eth0", "eth0/tx_bytes"} {
		if _, err := linkDirectory(input); err == nil {
			t.Fatalf("accepted invalid interface %q", input)
		}
	}
}
