package identity

import (
	"crypto/hmac"
	"crypto/sha1"
	"encoding/base64"
	"fmt"
	"hash/maphash"
	"net"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/go-chi/chi/v5"
)

type DesktopICE struct {
	stun   []string
	turn   [][]string
	seed   maphash.Seed
	secret string
}
type iceServer struct {
	URLs       []string `json:"urls"`
	Username   string   `json:"username,omitempty"`
	Credential string   `json:"credential,omitempty"`
}

func iceURLs(raw string, relay bool) ([]string, error) {
	if raw == "" || len(raw) > 1024 {
		return nil, fmt.Errorf("invalid desktop ICE URL list")
	}
	urls := strings.Split(raw, ",")
	if len(urls) > 4 {
		return nil, fmt.Errorf("too many desktop ICE URLs")
	}
	for _, address := range urls {
		scheme, authority, _ := strings.Cut(address, ":")
		hostPort, query, hasQuery := strings.Cut(authority, "?")
		host, port, err := net.SplitHostPort(hostPort)
		p, portErr := strconv.ParseUint(port, 10, 16)
		if err != nil || portErr != nil || p == 0 || host == "" || strings.ContainsAny(host, "@/\\#% ;\r\n\t") ||
			(!relay && (scheme != "stun" || hasQuery)) ||
			(relay && scheme != "turn" && scheme != "turns") ||
			(relay && hasQuery && query != "transport=tcp" && (scheme != "turn" || query != "transport=udp")) {
			return nil, fmt.Errorf("invalid desktop ICE URL")
		}
	}
	return urls, nil
}

func ParseDesktopICE(stun, turn, secret string) (DesktopICE, error) {
	var cfg DesktopICE
	if stun != "" {
		urls, err := iceURLs(stun, false)
		if err != nil {
			return DesktopICE{}, err
		}
		cfg.stun = urls
	}
	if turn == "" {
		if secret != "" {
			return DesktopICE{}, fmt.Errorf("desktop TURN secret requires TURN URLs")
		}
		return cfg, nil
	}
	if len(secret) < 32 || len(secret) > 256 {
		return DesktopICE{}, fmt.Errorf("invalid desktop TURN secret length")
	}
	if len(turn) > 16400 || strings.Count(turn, ";") >= 16 {
		return DesktopICE{}, fmt.Errorf("too many relay groups")
	}
	for _, raw := range strings.Split(turn, ";") {
		urls, err := iceURLs(raw, true)
		if err != nil {
			return DesktopICE{}, err
		}
		cfg.turn = append(cfg.turn, urls)
	}
	if len(cfg.turn) > 1 && !cfg.SupportsAgentRelay() {
		return DesktopICE{}, fmt.Errorf("every relay group needs TURN over UDP")
	}
	cfg.secret = secret
	cfg.seed = maphash.MakeSeed()
	return cfg, nil
}

func agentRelay(endpoint string) bool {
	return strings.HasPrefix(endpoint, "turn:") && !strings.HasSuffix(endpoint, "?transport=tcp")
}
func (c DesktopICE) SupportsAgentRelay() bool {
	for _, urls := range c.turn {
		if !slices.ContainsFunc(urls, agentRelay) {
			return false
		}
	}
	return len(c.turn) > 0
}

func (a *API) ConfigureDesktopICE(ice DesktopICE) { a.desktopICE = ice }

func (c DesktopICE) forSession(directOnly bool) DesktopICE {
	if directOnly {
		// Both peers must gather without TURN. Do not issue any relay credentials.
		return DesktopICE{stun: c.stun}
	}
	return c
}

func (c DesktopICE) servers(id string, agent bool, expires time.Time) []iceServer {
	servers := make([]iceServer, 0, 2)
	if len(c.stun) > 0 {
		servers = append(servers, iceServer{URLs: c.stun})
	}
	if len(c.turn) == 0 {
		return servers
	}
	// Both peers select the same group for the lifetime of this grant. A
	// process-local seed is sufficient because grants cannot survive restart.
	group := c.turn[maphash.String(c.seed, id)%uint64(len(c.turn))]
	urls := group
	if agent {
		urls = make([]string, 0, len(group))
		for _, endpoint := range group {
			if agentRelay(endpoint) {
				urls = append(urls, endpoint)
			}
		}
	}
	if len(urls) > 0 {
		role := "browser"
		if agent {
			role = "agent"
		}
		// Coturn's REST authentication format uses HMAC-SHA1 and a timestamped user.
		username := fmt.Sprintf("%d:%s-%s", expires.Unix(), id, role)
		mac := hmac.New(sha1.New, []byte(c.secret))
		_, _ = mac.Write([]byte(username))
		servers = append(servers, iceServer{URLs: urls, Username: username, Credential: base64.StdEncoding.EncodeToString(mac.Sum(nil))})
	}
	return servers
}

func (a *API) desktopICEServers(agent bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		id := chi.URLParam(r, "id")
		if _, _, ok := a.authorizeDesktop(w, r, id, agent, ""); !ok {
			return
		}
		expires, directOnly, exists := a.signals.desktopICEPolicy(id)
		if !exists {
			fail(w, 404, "desktop_ended")
			return
		}
		respond(w, 200, struct {
			ICEServers []iceServer `json:"iceServers"`
		}{a.desktopICE.forSession(directOnly).servers(id, agent, expires)})
	}
}
