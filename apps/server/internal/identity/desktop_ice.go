package identity

import (
	"crypto/hmac"
	"crypto/sha1"
	"encoding/base64"
	"fmt"
	"net"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/go-chi/chi/v5"
)

type DesktopICE struct {
	stun, turn []string
	secret     string
}
type iceServer struct {
	URLs       []string `json:"urls"`
	Username   string   `json:"username,omitempty"`
	Credential string   `json:"credential,omitempty"`
}

func ParseDesktopICE(stun, turn, secret string) (DesktopICE, error) {
	var cfg DesktopICE
	for _, group := range []struct {
		raw   string
		relay bool
		out   *[]string
	}{{stun, false, &cfg.stun}, {turn, true, &cfg.turn}} {
		if group.raw == "" {
			continue
		}
		if len(group.raw) > 1024 {
			return DesktopICE{}, fmt.Errorf("desktop ICE URL list too long")
		}
		*group.out = strings.Split(group.raw, ",")
		if len(*group.out) > 4 {
			return DesktopICE{}, fmt.Errorf("too many desktop ICE URLs")
		}
		for _, address := range *group.out {
			scheme, authority, _ := strings.Cut(address, ":")
			hostPort, query, hasQuery := strings.Cut(authority, "?")
			host, port, err := net.SplitHostPort(hostPort)
			p, portErr := strconv.ParseUint(port, 10, 16)
			if err != nil || portErr != nil || p == 0 || host == "" || strings.ContainsAny(host, "@/\\#% \r\n\t") ||
				(!group.relay && (scheme != "stun" || hasQuery)) ||
				(group.relay && scheme != "turn" && scheme != "turns") ||
				(group.relay && hasQuery && query != "transport=tcp" && (scheme != "turn" || query != "transport=udp")) {
				return DesktopICE{}, fmt.Errorf("invalid desktop ICE URL")
			}
		}
	}
	if len(cfg.turn) > 0 && (len(secret) < 32 || len(secret) > 256) {
		return DesktopICE{}, fmt.Errorf("invalid desktop TURN secret length")
	}
	if len(cfg.turn) == 0 && secret != "" {
		return DesktopICE{}, fmt.Errorf("desktop TURN secret requires TURN URLs")
	}
	cfg.secret = secret
	return cfg, nil
}

func agentRelay(endpoint string) bool {
	return strings.HasPrefix(endpoint, "turn:") && !strings.HasSuffix(endpoint, "?transport=tcp")
}
func (c DesktopICE) SupportsAgentRelay() bool {
	for _, endpoint := range c.turn {
		if agentRelay(endpoint) {
			return true
		}
	}
	return false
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
	urls := c.turn
	if agent {
		// The pinned Windows ICE implementation gathers TURN allocations over IPv4 UDP only.
		urls = make([]string, 0, len(c.turn))
		for _, endpoint := range c.turn {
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
		principal, ok := a.desktopPrincipal(w, r, agent)
		if !ok {
			return
		}
		id := chi.URLParam(r, "id")
		if _, ok := a.authorizeDesktop(w, r, id, principal, agent); !ok {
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
