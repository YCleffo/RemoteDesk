package main

import (
	"context"
	"fmt"
	"os"
	"time"

	"github.com/pion/webrtc/v4"
	"remotedesk.local/server/internal/network"
)

func run() error {
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Second)
	defer cancel()
	direct, err := network.Run(ctx, webrtc.Configuration{}, webrtc.Configuration{})
	if err != nil {
		return fmt.Errorf("direct: %w", err)
	}
	if direct.Local != "host" || direct.Remote != "host" {
		return fmt.Errorf("direct: unexpected ICE pair")
	}
	fmt.Printf("DIRECT_PASS local=%s remote=%s rtt=%s\n", direct.Local, direct.Remote, direct.RTT)
	secret := os.Getenv("TURN_TEST_SECRET")
	if len(secret) < 32 {
		return fmt.Errorf("isolated TURN test secret required")
	}
	for _, test := range []struct{ name, url string }{
		{"udp", "turn:turn:3478?transport=udp"},
		{"tcp", "turn:turn:3478?transport=tcp"},
		{"tls443", "turns:turn:443?transport=tcp"},
	} {
		config := func(label string) webrtc.Configuration {
			user, password := network.TurnCredential(secret, label, time.Now().Add(2*time.Minute))
			return webrtc.Configuration{ICETransportPolicy: webrtc.ICETransportPolicyRelay, ICEServers: []webrtc.ICEServer{{URLs: []string{test.url}, Username: user, Credential: password}}}
		}
		r, err := network.Run(ctx, config("a"), config("b"))
		if err != nil {
			return fmt.Errorf("TURN %s: %w", test.name, err)
		}
		if r.Local != "relay" || r.Remote != "relay" {
			return fmt.Errorf("TURN %s: expected relay-only pair", test.name)
		}
		fmt.Printf("TURN_%s_PASS local=%s remote=%s rtt=%s\n", test.name, r.Local, r.Remote, r.RTT)
	}
	for _, test := range []struct {
		name, url              string
		expired, wrongPassword bool
	}{
		{"wrong_password", "turn:turn:3478?transport=udp", false, true},
		{"expired", "turn:turn:3478?transport=udp", true, false},
		{"wrong_hostname", "turns:turn-invalid:443?transport=tcp", false, false},
	} {
		expiry := time.Now().Add(2 * time.Minute)
		if test.expired {
			expiry = time.Now().Add(-2 * time.Minute)
		}
		user, password := network.TurnCredential(secret, "denied", expiry)
		if test.wrongPassword {
			password = "invalid-test-credential"
		}
		cfg := webrtc.Configuration{ICETransportPolicy: webrtc.ICETransportPolicyRelay, ICEServers: []webrtc.ICEServer{{URLs: []string{test.url}, Username: user, Credential: password}}}
		if err := network.RequireNoRelay(ctx, cfg); err != nil {
			return fmt.Errorf("TURN %s: %w", test.name, err)
		}
		fmt.Printf("TURN_%s_DENIED\n", test.name)
	}
	return nil
}
func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
