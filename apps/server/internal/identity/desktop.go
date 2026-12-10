package identity

import (
	"crypto/sha256"
	"errors"
	"net/http"
	"regexp"
	"strings"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
	"github.com/pion/sdp/v3"
)

const desktopLease = 6 * time.Second
const desktopApproval = 60 * time.Second
const desktopNegotiation = 25 * time.Second
const maxCandidates = 32

var uuidText = regexp.MustCompile(`^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$`)

type candidate struct {
	Candidate string `json:"candidate"`
	Mid       string `json:"sdpMid"`
	Index     uint16 `json:"sdpMLineIndex"`
}

type desktopExchange struct {
	offerHash                                  [32]byte
	device, login, scope                       string
	consentBy, negotiateBy, browserBy, agentBy time.Time
	local, remote                              []candidate
	connected                                  bool
}

func (d *desktopExchange) deadline() time.Time {
	if d.agentBy.IsZero() {
		return sooner(d.consentBy, d.browserBy)
	}
	limit := sooner(d.browserBy, d.agentBy)
	if !d.connected {
		limit = sooner(limit, d.negotiateBy)
	}
	return limit
}

func (d *desktopExchange) expired(now time.Time) bool { return !now.Before(d.deadline()) }
func sooner(a, b time.Time) time.Time {
	if a.Before(b) {
		return a
	}
	return b
}

type desktopSnapshot struct {
	ID          string      `json:"id"`
	Scope       string      `json:"scope"`
	Phase       string      `json:"phase"`
	Offer       string      `json:"offer,omitempty"`
	Answer      string      `json:"answer,omitempty"`
	Candidates  []candidate `json:"candidates,omitempty"`
	LeaseMillis int64       `json:"leaseMs,omitempty"`
}

func (s *signalStore) deleteDesktop(id string) {
	if v, ok := s.items[id]; ok && v.desktop != nil {
		v.timer.Stop()
		delete(s.items, id)
	}
}
func (s *signalStore) dropDesktop(id string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.deleteDesktop(id)
}
func (s *signalStore) dropParticipant(id string, device bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if device {
		delete(s.presence, id)
	}
	for key, v := range s.items {
		if d := v.desktop; d != nil && ((device && d.device == id) || (!device && d.login == id)) {
			s.deleteDesktop(key)
		}
	}
}
func (s *signalStore) desktopExists(id string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	return s.items[id].desktop != nil
}
func (s *signalStore) desktopReplayMatches(id, offer string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	return s.items[id].desktop != nil && s.items[id].desktop.offerHash == sha256.Sum256([]byte(offer))
}
func (s *signalStore) desktopExpiry(id string) (time.Time, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	v := s.items[id]
	return v.Expires, v.desktop != nil
}
func (s *signalStore) desktopPresence(device string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.presence[device].After(time.Now())
}
func (s *signalStore) timerDesktop(id string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	if v := s.items[id]; v.desktop != nil {
		now := time.Now()
		next := sooner(v.Expires, v.desktop.deadline())
		if !v.desktop.negotiateBy.IsZero() && now.Before(v.desktop.negotiateBy) {
			next = sooner(next, v.desktop.negotiateBy)
		} else if v.desktop.connected {
			v.Offer, v.Answer = "", ""
			v.desktop.local, v.desktop.remote = nil, nil
			s.items[id] = v
		}
		v.timer.Reset(time.Until(next))
	}
}
func (s *signalStore) createDesktop(g Grant, login, offer string) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	now := time.Now()
	if !s.presence[g.DeviceID].After(now) {
		return 503
	}
	if len(s.items) >= maxSignals {
		return 429
	}
	perLogin := 0
	for _, v := range s.items {
		if v.desktop != nil {
			if v.desktop.device == g.DeviceID {
				return 409
			}
			if v.desktop.login == login {
				perLogin++
			}
		}
	}
	if perLogin >= 4 {
		return 429
	}
	if s.items == nil {
		s.items = make(map[string]exchange)
	}
	d := &desktopExchange{device: g.DeviceID, login: login, scope: g.Scope, offerHash: sha256.Sum256([]byte(offer)),
		consentBy: now.Add(desktopApproval), browserBy: now.Add(desktopLease)}
	v := exchange{Offer: offer, Expires: g.Expires, desktop: d}
	v.timer = time.AfterFunc(time.Until(d.deadline()), func() { s.timerDesktop(g.ID) })
	s.items[g.ID] = v
	return 201
}

// Discovery is authenticated and returns only this device's current pending request.
func (s *signalStore) discover(device string) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	now := time.Now()
	for id, until := range s.presence {
		if !until.After(now) {
			delete(s.presence, id)
		}
	}
	if s.presence == nil {
		s.presence = make(map[string]time.Time)
	}
	if len(s.presence) < 512 || s.presence[device].After(now) {
		s.presence[device] = now.Add(desktopLease)
	}
	for id, v := range s.items {
		if d := v.desktop; d != nil && d.device == device && d.agentBy.IsZero() {
			return id
		}
	}
	return ""
}

func validDesktopSDP(raw, scope string, answer bool) bool {
	if len(raw) == 0 || len(raw) > maxSDP {
		return false
	}
	var desc sdp.SessionDescription
	if desc.Unmarshal([]byte(raw)) != nil {
		return false
	}
	m := desc.MediaDescriptions
	if (scope == "view" && len(m) != 1) || (scope == "control" && len(m) != 2) {
		return false
	}
	if m[0].MediaName.Media != "video" || m[0].MediaName.Port.Value == 0 || strings.Join(m[0].MediaName.Protos, "/") != "UDP/TLS/RTP/SAVPF" {
		return false
	}
	direction := "recvonly"
	if answer {
		direction = "sendonly"
	}
	if _, ok := m[0].Attribute(direction); !ok {
		return false
	}
	for _, opposite := range []string{"inactive", "sendrecv", "sendonly", "recvonly"} {
		if _, ok := m[0].Attribute(opposite); ok && opposite != direction {
			return false
		}
	}
	h264 := false
	for _, attr := range m[0].Attributes {
		if attr.Key == "rtpmap" && strings.HasSuffix(strings.ToUpper(attr.Value), " H264/90000") {
			h264 = true
		}
	}
	if !h264 {
		return false
	}
	if len(m) == 2 {
		app := m[1]
		port, _ := app.Attribute("sctp-port")
		if app.MediaName.Media != "application" || app.MediaName.Port.Value == 0 || strings.Join(app.MediaName.Protos, "/") != "UDP/DTLS/SCTP" || strings.Join(app.MediaName.Formats, " ") != "webrtc-datachannel" || port != "5000" {
			return false
		}
	}
	if !hasDTLSICE(&desc, m[0]) {
		return false
	}
	return true
}

type desktopUpdate struct {
	Answer     string      `json:"answer,omitempty"`
	Connected  bool        `json:"connected,omitempty"`
	Candidates []candidate `json:"candidates,omitempty"`
}

func (u desktopUpdate) valid(agent bool) bool {
	if (!agent && (u.Answer != "" || u.Connected)) || (u.Answer != "" && len(u.Candidates) != 0) || len(u.Candidates) > 8 {
		return false
	}
	for _, c := range u.Candidates {
		if len(c.Candidate) > 512 || !strings.HasPrefix(c.Candidate, "candidate:") || len(c.Mid) > 16 || c.Index > 1 ||
			strings.ContainsFunc(c.Candidate+c.Mid, func(r rune) bool { return r < 32 || r > 126 || r == '"' || r == '\\' }) {
			return false
		}
	}
	return true
}

func (s *signalStore) exchangeDesktop(id string, agent bool, update desktopUpdate) (desktopSnapshot, int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.purge()
	v := s.items[id]
	d := v.desktop
	if d == nil {
		return desktopSnapshot{}, 404
	}
	now := time.Now()
	if agent && !d.agentBy.IsZero() && update.Answer != "" && v.Answer != update.Answer {
		return desktopSnapshot{}, 409
	}
	if agent && d.agentBy.IsZero() && update.Answer == "" && (update.Connected || len(update.Candidates) > 0) {
		return desktopSnapshot{}, 409
	}
	if agent && update.Answer != "" && d.agentBy.IsZero() {
		v.Answer = update.Answer
		d.agentBy = now.Add(desktopLease)
		d.negotiateBy = now.Add(desktopNegotiation)
		s.items[id] = v
	}
	if d.negotiateBy.IsZero() || now.Before(d.negotiateBy) {
		dst := &d.local
		if agent {
			dst = &d.remote
		}
		next := *dst
		for _, c := range update.Candidates {
			found := false
			for _, existing := range next {
				if existing == c {
					found = true
					break
				}
			}
			if !found {
				if len(next) >= maxCandidates {
					return desktopSnapshot{}, 429
				}
				next = append(next, c)
			}
		}
		*dst = next
	}
	if agent && !d.agentBy.IsZero() {
		d.agentBy = now.Add(desktopLease)
		d.connected = d.connected || update.Connected
		s.presence[d.device] = d.agentBy
	} else if !agent {
		d.browserBy = now.Add(desktopLease)
	}
	snap := desktopSnapshot{ID: id, Scope: d.scope, Phase: "awaiting-approval"}
	if !d.agentBy.IsZero() {
		snap.Phase = "connecting"
		if d.connected {
			snap.Phase = "active"
		}
		snap.LeaseMillis = time.Until(sooner(v.Expires, d.deadline())).Milliseconds()
	}
	if agent {
		snap.Offer = v.Offer
		snap.Candidates = append([]candidate(nil), d.local...)
	} else {
		snap.Answer = v.Answer
		snap.Candidates = append([]candidate(nil), d.remote...)
	}
	return snap, 200
}

func (a *API) devicePrincipal(w http.ResponseWriter, r *http.Request) (string, bool) {
	token, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	if !ok || !validToken(token) {
		fail(w, 401, "unauthenticated")
		return "", false
	}
	var id string
	err := a.db.QueryRow(r.Context(), `SELECT id::text FROM devices WHERE token_hash=$1 AND revoked_at IS NULL`, digest(token)).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return "", false
	}
	if err != nil {
		internal(w, err)
		return "", false
	}
	return id, true
}

func (a *API) desktopRoutes(r chi.Router) {
	r.Post("/desktop", a.createDesktop)
	r.Post("/desktop/{id}", a.updateDesktop(false))
	r.Get("/desktop/{id}/ice", a.desktopICEServers(false))
	r.Delete("/desktop/{id}", a.endDesktop(false))
	r.Post("/agent/desktop", a.discoverDesktop)
	r.Post("/agent/desktop/{id}", a.updateDesktop(true))
	r.Get("/agent/desktop/{id}/ice", a.desktopICEServers(true))
	r.Delete("/agent/desktop/{id}", a.endDesktop(true))
}

func (a *API) createDesktop(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	var body struct {
		ID     string `json:"id"`
		Device string `json:"deviceId"`
		Scope  string `json:"scope"`
		Offer  string `json:"offer"`
	}
	if !decode(w, r, &body) {
		return
	}
	if !uuidText.MatchString(body.ID) || (body.Scope != "view" && body.Scope != "control") || !validDesktopSDP(body.Offer, body.Scope, false) {
		fail(w, 400, "invalid_desktop_request")
		return
	}
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	var login string
	var local bool
	err = tx.QueryRow(r.Context(), `SELECT id::text,COALESCE(local_device_id::text=$2,false) FROM auth_sessions WHERE id=$1 AND revoked_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE`, p.ID, body.Device).Scan(&login, &local)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	if local {
		fail(w, 409, "local_device")
		return
	}
	var device string
	err = tx.QueryRow(r.Context(), `SELECT id::text FROM devices WHERE id::text=$1 AND account_id=$2 AND revoked_at IS NULL FOR UPDATE`, body.Device, p.Account).Scan(&device)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	g := Grant{ID: body.ID, DeviceID: device, Scope: body.Scope, Kind: "desktop", Active: true}
	err = tx.QueryRow(r.Context(), `INSERT INTO connection_grants(id,account_id,auth_session_id,device_id,scope,expires_at,kind)
	VALUES($1,$2,$3,$4,$5,clock_timestamp()+interval '30 minutes','desktop') ON CONFLICT(id) DO NOTHING RETURNING expires_at`, g.ID, p.Account, login, device, g.Scope).Scan(&g.Expires)
	if errors.Is(err, pgx.ErrNoRows) {
		err = tx.QueryRow(r.Context(), `SELECT expires_at FROM connection_grants WHERE id=$1 AND auth_session_id=$2 AND device_id=$3 AND scope=$4 AND kind='desktop' AND revoked_at IS NULL AND expires_at>clock_timestamp()`, g.ID, login, device, g.Scope).Scan(&g.Expires)
		if errors.Is(err, pgx.ErrNoRows) || (err == nil && !a.signals.desktopReplayMatches(g.ID, body.Offer)) {
			fail(w, 409, "request_already_used")
			return
		}
		if err != nil {
			internal(w, err)
			return
		}
		respond(w, 200, g)
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	if code := a.signals.createDesktop(g, login, body.Offer); code != 201 {
		reason := "host_busy"
		if code == 503 {
			reason = "host_offline"
		}
		if code == 429 {
			reason = "rate_limited"
		}
		fail(w, code, reason)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		a.signals.dropDesktop(g.ID)
		internal(w, err)
		return
	}
	respond(w, 201, g)
}

func (a *API) authorizeDesktop(w http.ResponseWriter, r *http.Request, id, principal string, agent bool) (string, bool) {
	column := "g.auth_session_id"
	if agent {
		column = "g.device_id"
	}
	var scope, reason string
	var valid bool
	err := a.db.QueryRow(r.Context(), `SELECT g.scope,(g.revoked_at IS NULL AND g.expires_at>clock_timestamp()),COALESCE(g.end_reason,'')
	FROM connection_grants g JOIN devices d ON d.id=g.device_id JOIN auth_sessions s ON s.id=g.auth_session_id
	WHERE g.id::text=$1 AND `+column+`=$2 AND g.kind='desktop'
	AND s.local_device_id IS DISTINCT FROM g.device_id
	AND d.revoked_at IS NULL AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp()`, id, principal).Scan(&scope, &valid, &reason)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "desktop_ended")
		return "", false
	}
	if err != nil {
		internal(w, err)
		return "", false
	}
	if !valid {
		if reason == "denied" && !agent {
			fail(w, 403, "desktop_denied")
		} else {
			fail(w, 404, "desktop_ended")
		}
		return "", false
	}
	return scope, true
}

func (a *API) desktopPrincipal(w http.ResponseWriter, r *http.Request, agent bool) (string, bool) {
	if agent {
		return a.devicePrincipal(w, r)
	}
	p, ok := a.auth(w, r)
	return p.ID, ok
}

func (a *API) discoverDesktop(w http.ResponseWriter, r *http.Request) {
	device, ok := a.devicePrincipal(w, r)
	if !ok {
		return
	}
	id := a.signals.discover(device)
	if id == "" {
		w.WriteHeader(204)
		return
	}
	if _, ok = a.authorizeDesktop(w, r, id, device, true); !ok {
		return
	}
	snap, code := a.signals.exchangeDesktop(id, true, desktopUpdate{})
	if code == 404 {
		w.WriteHeader(204)
		return
	}
	respond(w, code, snap)
}

func (a *API) updateDesktop(agent bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		principal, ok := a.desktopPrincipal(w, r, agent)
		if !ok {
			return
		}
		id := chi.URLParam(r, "id")
		scope, ok := a.authorizeDesktop(w, r, id, principal, agent)
		if !ok {
			return
		}
		var u desktopUpdate
		if !decode(w, r, &u) {
			return
		}
		if !u.valid(agent) || (u.Answer != "" && !validDesktopSDP(u.Answer, scope, true)) {
			fail(w, 400, "invalid_desktop_signal")
			return
		}
		if u.Answer != "" {
			// Audit consent only from the authenticated, selected host. A failed write never activates the exchange.
			if !a.signals.desktopExists(id) {
				fail(w, 404, "desktop_ended")
				return
			}
			tag, err := a.db.Exec(r.Context(), `UPDATE connection_grants SET approved_at=COALESCE(approved_at,clock_timestamp()) WHERE id::text=$1 AND revoked_at IS NULL`, id)
			if err != nil {
				internal(w, err)
				return
			}
			if tag.RowsAffected() == 0 {
				fail(w, 404, "desktop_ended")
				return
			}
		}
		snap, code := a.signals.exchangeDesktop(id, agent, u)
		if code != 200 {
			fail(w, code, "desktop_signal_unavailable")
			return
		}
		respond(w, 200, snap)
	}
}

func (a *API) endDesktop(agent bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		principal, ok := a.desktopPrincipal(w, r, agent)
		if !ok {
			return
		}
		id := chi.URLParam(r, "id")
		column, before, after := "auth_session_id", "closed", "closed"
		if agent {
			column, before, after = "device_id", "denied", "host_stopped"
		}
		tag, err := a.db.Exec(r.Context(), `UPDATE connection_grants SET revoked_at=COALESCE(revoked_at,clock_timestamp()),
		end_reason=COALESCE(end_reason,CASE WHEN approved_at IS NULL THEN $3 ELSE $4 END)
		WHERE id::text=$1 AND `+column+`=$2 AND kind='desktop'`, id, principal, before, after)
		if err != nil {
			internal(w, err)
			return
		}
		if tag.RowsAffected() == 0 {
			fail(w, 404, "not_found")
			return
		}
		a.signals.dropDesktop(id)
		w.WriteHeader(204)
	}
}
