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
	if !validDesktopSDP(view, "view", false, false) || !validDesktopSDP(control, "control", false, false) {
		t.Fatal("valid offers rejected")
	}
	if validDesktopSDP(control, "view", false, false) || validDesktopSDP(view, "control", false, false) || validDesktopSDP(control, "control", true, false) {
		t.Fatal("unexpected media, channel or direction accepted")
	}
	if !validDesktopSDP(strings.Replace(control, "recvonly", "sendonly", 1), "control", true, false) {
		t.Fatal("valid answer rejected")
	}
	if validDesktopSDP(strings.Replace(control, "H264", "VP8", 1), "control", false, false) {
		t.Fatal("missing H.264 accepted")
	}
}

func TestDesktopLeaseConsentReplayAndRevocation(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "one", DeviceID: "device", Scope: "control", Expires: time.Now().Add(time.Minute)}
	if code := s.createDesktop(g, "login", "offer"); code != 503 {
		t.Fatalf("offline: %d", code)
	}
	s.discover(g.DeviceID, HostFeatures{})
	if code := s.createDesktop(g, "login", "offer"); code != 201 {
		t.Fatalf("create: %d", code)
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	if !s.desktopReplayMatches(g.ID, "offer", DesktopRights{}, false) || s.desktopReplayMatches(g.ID, "changed", DesktopRights{}, false) {
		t.Fatal("idempotency not bound to the original offer")
	}
	second := g
	second.ID = "second"
	if s.createDesktop(second, "another login", "offer") != 409 {
		t.Fatal("two simultaneous controllers")
	}
	if got := s.discover(g.DeviceID, HostFeatures{}); got != g.ID {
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
	if got := s.discover(g.DeviceID, HostFeatures{}); got != "" {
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
	s.discover("dev", HostFeatures{})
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
	id := s.discover("dev", HostFeatures{})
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

func TestDesktopDataRightsRequireNegotiationExactConsentAndCurrentLease(t *testing.T) {
	s := new(signalStore)
	rights := DataRights{List: true, Read: true}
	g := Grant{ID: "session", DeviceID: "pc", Scope: "control", DesktopRights: DesktopRights{Data: rights}, Expires: time.Now().Add(time.Minute)}
	s.discover("pc", HostFeatures{})
	if s.createDesktop(g, "login", "offer") != 422 {
		t.Fatal("non-capable host")
	}
	s.discover("pc", HostFeatures{DataVersion: 1})
	if s.createDesktop(g, "login", "offer") != 201 {
		t.Fatal("capable host")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	if s.discover("pc", HostFeatures{}) != "" || s.discover("pc", HostFeatures{DataVersion: 1}) != g.ID {
		t.Fatal("unexpected discovery")
	}
	if s.desktopReplayMatches(g.ID, "offer", DesktopRights{}, false) {
		t.Fatal("grant replay with changed rights")
	}
	for _, bad := range []DataRights{{}, {List: true, Write: true}, {Clipboard: true}} {
		if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "answer", DesktopRights: DesktopRights{Data: bad}}); code != 403 {
			t.Fatal("consent mismatch")
		}
	}
	if _, code := s.exchangeDesktop(g.ID, false, desktopUpdate{DesktopRights: DesktopRights{Data: rights}}); code != 403 {
		t.Fatal("client cannot change approval")
	}
	snap, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "answer", DesktopRights: DesktopRights{Data: rights}})
	if code != 200 || snap.LeaseMillis <= 0 || snap.Data != rights {
		t.Fatal("approval")
	}
	s.dropParticipant("pc", true)
	if _, ok := s.desktopRights(g.ID); ok {
		t.Fatal("rights after revocation")
	}
	if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true}); code != 404 {
		t.Fatal("renewed revoked grant")
	}
}
func TestDataRightsBounds(t *testing.T) {
	for _, bad := range []DataRights{{Read: true}, {Write: true}, {Replace: true, List: true}, {Folders: true}, {Write: true, Read: true}} {
		if bad.valid("control") {
			t.Fatal("accepted rights missing dependencies")
		}
	}
	for _, valid := range []DataRights{{List: true}, {List: true, Write: true, Folders: true, Replace: true}, {Clipboard: true}} {
		if !valid.valid("control") || valid.valid("view") {
			t.Fatal("data scope")
		}
	}
	if (desktopUpdate{DesktopRights: DesktopRights{Data: DataRights{List: true}}}).valid(true) {
		t.Fatal("changed rights during renewal")
	}
}

func TestAudioConsentIsIndependentOfControlAndCannotBeAddedMidSession(t *testing.T) {
	audio := strings.Join([]string{"m=audio 9 UDP/TLS/RTP/SAVPF 111", "c=IN IP4 0.0.0.0", "a=mid:1", "a=recvonly", "a=rtpmap:111 opus/48000/2", "a=fingerprint:sha-256 " + strings.Repeat("AA:", 31) + "AA", "a=ice-ufrag:synthetic", "a=ice-pwd:synthetic-password", "a=setup:actpass", ""}, "\r\n")
	offer := desktopSDP(false) + audio
	answer := strings.ReplaceAll(offer, "recvonly", "sendonly")
	if !validDesktopSDP(offer, "view", false, true) || !validDesktopSDP(answer, "view", true, true) {
		t.Fatal("audio viewing denied")
	}
	for _, invalid := range []string{desktopSDP(false), offer + audio, strings.Replace(offer, "opus/48000/2", "PCMU/8000", 1), strings.Replace(offer, "recvonly", "sendrecv", 2), desktopSDP(true) + audio} {
		if validDesktopSDP(invalid, "view", false, true) {
			t.Fatal("unexpected media accepted")
		}
	}
	if validDesktopSDP(offer, "view", false, false) || validDesktopSDP(offer, "control", false, true) {
		t.Fatal("media not bound to scope")
	}
	s := new(signalStore)
	g := Grant{ID: "audio", DeviceID: "device", Scope: "view", DesktopRights: DesktopRights{Audio: true}, Expires: time.Now().Add(time.Minute)}
	s.discover(g.DeviceID, HostFeatures{DataVersion: 1})
	if s.createDesktop(g, "viewer", offer) != 422 {
		t.Fatal("legacy agent accepted audio")
	}
	features := HostFeatures{MediaVersion: 1}
	s.discover(g.DeviceID, features)
	if s.createDesktop(g, "viewer", offer) != 201 {
		t.Fatal("valid media request denied")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	if s.discover(g.DeviceID, HostFeatures{}) != "" || s.discover(g.DeviceID, features) != g.ID {
		t.Fatal("discovery does not match capabilities")
	}
	if s.desktopReplayMatches(g.ID, offer, DesktopRights{}, false) {
		t.Fatal("replay without requested audio")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: answer}); status != 403 {
		t.Fatal("audio without consent")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{AudioUnavailable: true}); status != 403 {
		t.Fatal("viewer set host status")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{AudioMuted: true}); status != 403 {
		t.Fatal("host set viewer preference")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{VideoSettings: VideoSettings{Quality: "unlimited"}}); status != 403 {
		t.Fatal("invalid bitrate profile")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{AudioMuted: true, VideoSettings: VideoSettings{Quality: "economy"}}); status != 200 {
		t.Fatal("preferences denied")
	}
	initial, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: answer, DesktopRights: g.DesktopRights})
	if status != 200 || !initial.Audio || !initial.AudioMuted || initial.Quality != "economy" {
		t.Fatal("media settings lost")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Encoder: "hardware"}); status != 403 {
		t.Fatal("spoofed encoder")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Encoder: "unexpected"}); status != 403 {
		t.Fatal("unexpected encoder")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true, AudioUnavailable: true, Encoder: "software"}); status != 200 {
		t.Fatal("audio status denied")
	}
	snap, status := s.exchangeDesktop(g.ID, false, desktopUpdate{})
	if status != 200 || snap.Encoder != "software" || snap.MediaVersion != 1 || !snap.AudioUnavailable || snap.Phase != "active" {
		t.Fatal("audio failure should preserve the video session")
	}
	s.dropDesktop(g.ID)
	g.DesktopRights = DesktopRights{}
	if s.createDesktop(g, "viewer", desktopSDP(false)) != 201 {
		t.Fatal("silent view denied")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: answer, DesktopRights: DesktopRights{Audio: true}}); status != 403 {
		t.Fatal("added audio mid-session")
	}
}

func TestMonitorRequestBoundToConsentAndPublishedFrame(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "switch", DeviceID: "host", Scope: "view", Expires: time.Now().Add(time.Minute)}
	s.discover(g.DeviceID, HostFeatures{MediaVersion: 1, MonitorCount: 3})
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	for _, n := range []uint8{1, 2, 4, 9} {
		g.Monitors = n
		if s.createDesktop(g, "viewer", desktopSDP(false)) != 422 {
			t.Fatal("unexpected monitor set accepted")
		}
	}
	g.Monitors = 3
	if s.createDesktop(g, "viewer", desktopSDP(false)) != 201 {
		t.Fatal("valid monitors rejected")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "answer"}); status != 403 {
		t.Fatal("unsolicited display set")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Monitor: 1}); status != 403 {
		t.Fatal("switch before approval")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "answer", DesktopRights: g.DesktopRights}); status != 200 {
		t.Fatal("consent denied")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true}); status != 200 {
		t.Fatal("connection rejected")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Monitor: 3}); status != 403 {
		t.Fatal("fourth monitor not present")
	}
	if snap, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Monitor: 1}); status != 200 || snap.Monitor != 0 {
		t.Fatal("switch reported before frame")
	}
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Monitor: 2}); status != 403 {
		t.Fatal("concurrent change")
	}
	if snap, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true}); status != 200 || snap.Monitor != 1 {
		t.Fatal("request not delivered to agent")
	}
	if _, status := s.exchangeDesktop(g.ID, true, desktopUpdate{Connected: true, Monitor: 1}); status != 200 {
		t.Fatal("delivery rejected")
	}
	if snap, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Monitor: 1}); status != 200 || snap.Monitor != 1 {
		t.Fatal("missing frame acknowledgement")
	}
	s.dropDesktop(g.ID)
	g.Monitors = 0
	if s.createDesktop(g, "viewer", desktopSDP(false)) != 201 {
		t.Fatal("default monitor rejected")
	}
	s.exchangeDesktop(g.ID, true, desktopUpdate{Answer: "answer", Connected: true})
	if _, status := s.exchangeDesktop(g.ID, false, desktopUpdate{Monitor: 1}); status != 403 {
		t.Fatal("switch outside consent")
	}
}

func TestSessionRouteAndBoundedVideoSettings(t *testing.T) {
	s := new(signalStore)
	g := Grant{ID: "video", DeviceID: "pc", Scope: "view", DirectOnly: true, Expires: time.Now().Add(time.Minute)}
	s.discover(g.DeviceID, HostFeatures{MediaVersion: 1})
	if s.createDesktop(g, "login", "offer") != 201 {
		t.Fatal("valid request denied")
	}
	t.Cleanup(func() { s.dropDesktop(g.ID) })
	if !s.desktopReplayMatches(g.ID, "offer", g.DesktopRights, true) || s.desktopReplayMatches(g.ID, "offer", g.DesktopRights, false) {
		t.Fatal("route changed on replay")
	}
	expiry, direct, ok := s.desktopICEPolicy(g.ID)
	if !ok || !direct || expiry != g.Expires {
		t.Fatal("direct-only policy lost")
	}
	cfg, err := ParseDesktopICE("stun:stun.test:3478", "turn:turn.test:3478", strings.Repeat("x", 32))
	if err != nil {
		t.Fatal(err)
	}
	for _, agent := range []bool{true, false} {
		servers := cfg.forSession(direct).servers(g.ID, agent, expiry)
		if len(servers) != 1 || len(servers[0].URLs) != 1 || servers[0].URLs[0] != cfg.stun[0] || servers[0].Credential != "" || len(cfg.forSession(false).servers(g.ID, agent, expiry)) != 2 {
			t.Fatal("direct-only session did not isolate TURN")
		}
	}
	for _, bad := range []VideoSettings{{FPS: 31}, {FPS: 1}, {MaxKbps: 1}, {MaxKbps: 4500}, {Quality: "unknown"}} {
		if _, code := s.exchangeDesktop(g.ID, false, desktopUpdate{VideoSettings: bad}); code != 403 {
			t.Fatal("unsupported video option")
		}
	}
	settings := VideoSettings{FPS: 15, MaxKbps: 1500, Quality: "detail", Software: true}
	if _, code := s.exchangeDesktop(g.ID, true, desktopUpdate{VideoSettings: settings}); code != 403 {
		t.Fatal("agent changed browser preferences")
	}
	if _, code := s.exchangeDesktop(g.ID, false, desktopUpdate{VideoSettings: settings}); code != 200 {
		t.Fatal("rejected media configuration")
	}
	if snap, code := s.exchangeDesktop(g.ID, true, desktopUpdate{}); code != 200 || !snap.DirectOnly || snap.VideoSettings != settings {
		t.Fatal("preferences lost")
	}
	if snap, code := s.exchangeDesktop(g.ID, false, desktopUpdate{}); code != 200 || !snap.DirectOnly || snap.VideoSettings != (VideoSettings{}) {
		t.Fatal("reset changed route or retained options")
	}
	s.dropDesktop(g.ID)
	if _, _, exists := s.desktopICEPolicy(g.ID); exists {
		t.Fatal("policy retained after revoke")
	}
	g.ID = "legacy"
	s.discover(g.DeviceID, HostFeatures{})
	if s.createDesktop(g, "login", "offer") != 201 {
		t.Fatal("legacy request denied")
	}
	if _, code := s.exchangeDesktop(g.ID, false, desktopUpdate{VideoSettings: settings}); code != 403 {
		t.Fatal("legacy agent allowed unnegotiated settings")
	}
}
