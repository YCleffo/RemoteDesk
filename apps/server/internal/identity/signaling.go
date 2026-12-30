package identity

import (
	"errors"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
	"github.com/pion/sdp/v3"
)

const maxSignals = 128 // Diagnostic exchanges, including cancellation tombstones.
const maxDesktops = 1200
const maxHosts = 4096
const maxSDP = 7000

// Diagnostic-only exchange: a single data-channel offer and explicitly approved answer.
// No media, remote input, agent commands or arbitrary server-side peer connections.
type exchange struct {
	Closed  bool   `json:"-"`
	Offer   string `json:"offer"`
	Answer  string `json:"answer,omitempty"`
	timer   *time.Timer
	Expires time.Time `json:"expiresAt"`
	desktop *desktopExchange
}
type signalStore struct {
	mu                sync.Mutex
	items             map[string]exchange
	presence          map[string]hostPresence
	byDevice          map[string]string
	byLogin           map[string]map[string]struct{}
	nextPresenceSweep time.Time
}

// Caller holds mu. Check the requested item even if its timer has not run yet.
func (s *signalStore) expire(id string) {
	item, ok := s.items[id]
	if !ok {
		return
	}
	now := time.Now()
	if item.Expires.After(now) && (item.desktop == nil || !item.desktop.expired(now)) {
		return
	}
	if item.desktop != nil {
		s.deleteDesktop(id)
		return
	}
	item.timer.Stop()
	delete(s.items, id)
}

// Capacity checks may reclaim delayed timers, but renewals never scan other sessions.
func (s *signalStore) full(desktop bool) bool {
	atLimit := func() bool {
		if desktop {
			return len(s.byDevice) >= maxDesktops
		}
		return len(s.items)-len(s.byDevice) >= maxSignals
	}
	if !atLimit() {
		return false
	}
	for id := range s.items {
		s.expire(id)
	}
	return atLimit()
}
func (s *signalStore) create(id, offer string, expires time.Time) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	if !expires.After(time.Now()) {
		return http.StatusNotFound
	}
	if _, exists := s.items[id]; exists {
		return http.StatusConflict
	}
	if s.full(false) {
		return http.StatusTooManyRequests
	}
	if s.items == nil {
		s.items = make(map[string]exchange)
	}
	item := exchange{Offer: offer, Expires: expires}
	item.timer = time.AfterFunc(time.Until(expires), func() { s.mu.Lock(); defer s.mu.Unlock(); s.expire(id) })
	s.items[id] = item
	return http.StatusCreated
}
func (s *signalStore) get(id string) (exchange, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	v, ok := s.items[id]
	return v, ok && !v.Closed
}
func (s *signalStore) answer(id, answer string) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	v, ok := s.items[id]
	if !ok || v.Closed || v.desktop != nil {
		return http.StatusNotFound
	}
	if v.Answer != "" {
		return http.StatusConflict
	}
	v.Answer = answer
	s.items[id] = v
	return http.StatusOK
}

func (s *signalStore) closed(id string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	v, ok := s.items[id]
	return ok && v.Closed
}

// close also reserves a bounded tombstone if cancellation precedes the offer.
// An overloaded store reports failure instead of claiming cancellation succeeded.
func (s *signalStore) close(id string, expires time.Time) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	if item, ok := s.items[id]; ok {
		if item.desktop != nil {
			return http.StatusNotFound
		}
		item.Offer = ""
		item.Answer = ""
		item.Closed = true
		s.items[id] = item
		return http.StatusNoContent
	}
	if !expires.After(time.Now()) {
		return http.StatusNotFound
	}
	if s.full(false) {
		return http.StatusTooManyRequests
	}
	if s.items == nil {
		s.items = make(map[string]exchange)
	}
	item := exchange{Closed: true, Expires: expires}
	item.timer = time.AfterFunc(time.Until(expires), func() { s.mu.Lock(); defer s.mu.Unlock(); s.expire(id) })
	s.items[id] = item
	return http.StatusNoContent
}

func validDiagnosticSDP(raw string) bool {
	if len(raw) == 0 || len(raw) > maxSDP {
		return false
	}
	var desc sdp.SessionDescription
	if err := desc.Unmarshal([]byte(raw)); err != nil {
		return false
	}
	if len(desc.MediaDescriptions) != 1 {
		return false
	}
	m := desc.MediaDescriptions[0]
	if m.MediaName.Media != "application" || m.MediaName.Port.Value == 0 ||
		strings.Join(m.MediaName.Protos, "/") != "UDP/DTLS/SCTP" ||
		len(m.MediaName.Formats) != 1 || m.MediaName.Formats[0] != "webrtc-datachannel" {
		return false
	}
	if !hasDTLSICE(&desc, m) {
		return false
	}
	port, ok := m.Attribute("sctp-port")
	return ok && port == "5000"
}

func hasDTLSICE(desc *sdp.SessionDescription, m *sdp.MediaDescription) bool {
	for _, key := range []string{"fingerprint", "ice-ufrag", "ice-pwd", "setup"} {
		v, ok := m.Attribute(key)
		if !ok {
			v, ok = desc.Attribute(key)
		}
		if !ok || strings.TrimSpace(v) == "" {
			return false
		}
	}
	return true
}

// Resolve current authorization on every operation. An account login other than
// the grant's originating session cannot use the exchange, even for the same owner.
func (a *API) signalGrant(w http.ResponseWriter, r *http.Request, agent bool) (string, time.Time, bool) {
	id := chi.URLParam(r, "id")
	var expires time.Time
	var principalID, column string
	if agent {
		var ok bool
		principalID, ok = a.devicePrincipal(w, r)
		if !ok {
			return "", expires, false
		}
		column = "g.device_id"
	} else {
		p, ok := a.auth(w, r)
		if !ok {
			return "", expires, false
		}
		principalID = p.ID
		column = "g.auth_session_id"
	}
	// column is one of two compile-time literals above, not request data.
	err := a.db.QueryRow(r.Context(), `SELECT g.id::text,g.expires_at FROM connection_grants g
 JOIN devices d ON d.id=g.device_id JOIN auth_sessions s ON s.id=g.auth_session_id
 WHERE g.id::text=$1 AND `+column+`=$2 AND g.revoked_at IS NULL AND g.expires_at>clock_timestamp()
 AND d.revoked_at IS NULL AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp() AND g.kind='diagnostic'`, id, principalID).Scan(&id, &expires)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return "", expires, false
	}
	if err != nil {
		internal(w, err)
		return "", expires, false
	}
	return id, expires, true
}
func (a *API) signalOffer(w http.ResponseWriter, r *http.Request) {
	id, expires, ok := a.signalGrant(w, r, false)
	if !ok {
		return
	}
	var body struct {
		SDP string `json:"sdp"`
	}
	if !decode(w, r, &body) {
		return
	}
	if !validDiagnosticSDP(body.SDP) {
		fail(w, 400, "invalid_diagnostic_sdp")
		return
	}
	code := a.signals.create(id, body.SDP, expires)
	if code != 201 {
		fail(w, code, "exchange_unavailable")
		return
	}
	respond(w, 201, map[string]any{"expiresAt": expires})
}

func (a *API) signalGet(agent bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		wait := r.URL.Query().Get("wait")
		if wait != "" && ((agent && wait != "offer") || (!agent && wait != "answer")) {
			fail(w, 400, "invalid_wait")
			return
		}
		if wait != "" {
			select {
			case a.signalWaitSlots <- struct{}{}:
				defer func() { <-a.signalWaitSlots }()
			default:
				w.Header().Set("Retry-After", "1")
				fail(w, 429, "rate_limited")
				return
			}
		}
		deadline := time.Now().Add(4 * time.Second)
		ticker := time.NewTicker(300 * time.Millisecond)
		defer ticker.Stop()
		for {
			id, _, ok := a.signalGrant(w, r, agent)
			if !ok {
				return
			}
			v, ok := a.signals.get(id)
			if ok && (wait != "answer" || v.Answer != "") {
				respond(w, 200, v)
				return
			}
			if wait == "" || a.signals.closed(id) {
				fail(w, 404, "not_found")
				return
			}
			if !time.Now().Before(deadline) {
				w.WriteHeader(204)
				return
			}
			select {
			case <-r.Context().Done():
				return
			case <-ticker.C:
			}
		}
	}
}

func (a *API) signalAnswer(w http.ResponseWriter, r *http.Request) {
	id, _, ok := a.signalGrant(w, r, true)
	if !ok {
		return
	}
	var body struct {
		SDP      string `json:"sdp"`
		Approved bool   `json:"approved"`
	}
	if !decode(w, r, &body) {
		return
	}
	if !body.Approved {
		fail(w, 403, "device_approval_required")
		return
	}
	if !validDiagnosticSDP(body.SDP) {
		fail(w, 400, "invalid_diagnostic_sdp")
		return
	}
	code := a.signals.answer(id, body.SDP)
	if code != 200 {
		fail(w, code, "exchange_unavailable")
		return
	}
	respond(w, 200, map[string]string{"status": "answered"})
}
func (a *API) signalDelete(agent bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		id, expires, ok := a.signalGrant(w, r, agent)
		if !ok {
			return
		}
		code := a.signals.close(id, expires)
		if code != http.StatusNoContent {
			fail(w, code, "exchange_unavailable")
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}
}
