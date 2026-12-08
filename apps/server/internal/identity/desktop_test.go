package identity

import (
	"crypto/hmac"
	"crypto/sha1"
	"encoding/base64"
	"fmt"
	"strings"
	"sync"
	"testing"
	"time"
)

func desktopSDP(control bool) string {
	lines := []string{"v=0", "o=- 1 1 IN IP4 0.0.0.0", "s=-", "t=0 0", "m=video 9 UDP/TLS/RTP/SAVPF 102", "c=IN IP4 0.0.0.0", "a=mid:0", "a=recvonly", "a=rtpmap:102 H264/90000", "a=fingerprint:sha-256 " + strings.Repeat("AA:", 31) + "AA", "a=ice-ufrag:synthetic", "a=ice-pwd:synthetic-password", "a=setup:actpass"}
	if control {
		lines = append(lines, "m=application 9 UDP/DTLS/SCTP webrtc-datachannel", "c=IN IP4 0.0.0.0", "a=mid:1", "a=sctp-port:5000")
	}
	return strings.Join(append(lines, ""), "\r\n")
}

func TestDesktopSDPSeparatesViewFromControl(t *testing.T) {
	view, control := desktopSDP(false), desktopSDP(true)
	if !validDesktopSDP(view, "view", false) || !validDesktopSDP(control, "control", false) {
		t.Fatal("valid offers rejected")
	}
	if validDesktopSDP(control, "view", false) || validDesktopSDP(view, "control", false) || validDesktopSDP(control, "control", true) {
		t.Fatal("unexpected media, channel or direction accepted")
	}
	if !validDesktopSDP(strings.Replace(control, "recvonly", "sendonly", 1), "control", true) {
		t.Fatal("valid answer rejected")
	}
	if validDesktopSDP(strings.Replace(control, "H264", "VP8", 1), "control", false) {
		t.Fatal("missing H.264 accepted")
	}
}

func TestDesktopLeaseConsentReplayAndRevocation(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "one", DeviceID: "device", Scope: "control", Expires: time.Now().Add(time.Minute)}
	if code := s.createDesktop(g, "login", "offer"); code != 503 {
		t.Fatalf("offline: %d", code)
	}
	s.discover(g.DeviceID)
	if code := s.createDesktop(g, "login", "offer"); code != 201 {
		t.Fatalf("create: %d", code)
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	if !s.desktopReplayMatches(g.ID, "offer") || s.desktopReplayMatches(g.ID, "changed") {
		t.Fatal("idempotency not bound to the original offer")
	}
	second := g
	second.ID = "second"
	if s.createDesktop(second, "another login", "offer") != 409 {
		t.Fatal("two simultaneous controllers")
	}
	if got := s.discover(g.DeviceID); got != g.ID {
		t.Fatalf("pending request: %q", got)
	}
	c := candidate{"candidate:foundation 1 udp 123 192.0.2.1 3345 typ host", "0", 0}
	u := desktopUpdate{Candidates: []candidate{c, c}}
	if _, code := s.exchangeDesktop(g.ID, false, u); code != 200 {
		t.Fatal(code)
	}
	if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true}); code != 409 {
		t.Fatal("connected without consent")
	}
	pending, _ := s.exchangeDesktop(g.ID, true, desktopUpdate{})
	if pending.LeaseMillis != 0 || pending.Phase != "awaiting-approval" || len(pending.Candidates) != 1 {
		t.Fatalf("pending: %+v", pending)
	}
	approved, _ := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "answer"})
	if approved.LeaseMillis <= 0 || approved.Phase != "connecting" {
		t.Fatalf("approval: %+v", approved)
	}
	if got := s.discover(g.DeviceID); got != "" {
		t.Fatal("consumed consent discoverable")
	}
	if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "changed"}); code != 409 {
		t.Fatal("answer overwritten")
	}
	if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true}); code != 200 {
		t.Fatal(code)
	}
	active, _ := s.exchangeDesktop(g.ID, false, desktopUpdate{})
	if active.Phase != "active" || active.Answer != "answer" || active.LeaseMillis <= 0 {
		t.Fatalf("activation: %+v", active)
	}
	s.dropParticipant("login", false)
	if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{}); code != 404 {
		t.Fatal("revoked lease renewed")
	}
}

func TestDesktopConcurrentAdmissionAndExpiredLeaseCannotRevive(t *testing.T) {
	s := new(signalStore)
	s.discover("dev")
	results := make(chan int, 20)
	var wg sync.WaitGroup
	for i := range 20 {
		wg.Go(func() {
			results <- s.createDesktop(Grant{ID: fmt.Sprint(i), DeviceID: "dev", Scope: "view", Expires: time.Now().Add(time.Minute)}, "login", "offer")
		})
	}
	wg.Wait()
	close(results)
	created := 0
	for code := range results {
		if code == 201 {
			created++
		} else if code != 409 {
			t.Fatal(code)
		}
	}
	if created != 1 {
		t.Fatalf("created %d", created)
	}
	id := s.discover("dev")
	s.exchangeDesktop(id, true, desktopUpdate{Answer: "answer"})
	s.mu.Lock()
	s.items[id].desktop.agentBy = time.Now().Add(-time.Millisecond)
	s.mu.Unlock()
	if _, code := s.exchangeDesktop(id, true, desktopUpdate{}); code != 404 || s.desktopExists(id) {
		t.Fatal("expired grant reactivated")
	}
}

func TestDesktopCoturnCredentialsExpireWithGrantAndSeparateParticipants(t *testing.T) {
	secret := strings.Repeat("synthetic-", 6)
	turn := "turn:relay.example.test:3478?transport=udp,turn:relay.example.test:3478?transport=tcp,turns:relay.example.test:5349?transport=tcp"
	cfg, err := ParseDesktopICE("stun:relay.example.test:3478", turn, secret)
	if err != nil {
		t.Fatal(err)
	}
	exp := time.Unix(1_800_000_000, 0)
	browser, host := cfg.servers("id", false, exp), cfg.servers("id", true, exp)
	if len(browser) != 2 || len(browser[1].URLs) != 3 || len(host) != 2 || len(host[1].URLs) != 1 || browser[1].Username == host[1].Username {
		t.Fatal("incorrect ICE endpoint or participant selection")
	}
	if browser[1].Username != "1800000000:id-browser" {
		t.Fatal("incorrect credential expiry")
	}
	mac := hmac.New(sha1.New, []byte(secret))
	_, _ = mac.Write([]byte(browser[1].Username))
	if browser[1].Credential != base64.StdEncoding.EncodeToString(mac.Sum(nil)) {
		t.Fatal("incompatible Coturn credential")
	}
	if _, err := ParseDesktopICE("", turn, ""); err == nil {
		t.Fatal("enabled unauthenticated relay")
	}
	if _, err := ParseDesktopICE("", "turns:relay.example.test:443?transport=udp", secret); err == nil {
		t.Fatal("accepted unsupported TURN scheme")
	}
}
