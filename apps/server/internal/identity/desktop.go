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

// Data rights live only as long as the authenticated desktop exchange.
type DataRights struct {
	List      bool `json:"list,omitempty"`
	Read      bool `json:"read,omitempty"`
	Write     bool `json:"write,omitempty"`
	Folders   bool `json:"folders,omitempty"`
	Replace   bool `json:"replace,omitempty"`
	Clipboard bool `json:"clipboard,omitempty"`
}

func (p DataRights) valid(scope string) bool {
	if p == (DataRights{}) {
		return true
	}
	return scope == "control" && (!(p.Read || p.Write) || p.List) &&
		(!(p.Folders || p.Replace) || p.Write)
}

// Audio and monitor selection are independent of control and data rights.
const maxMonitors = 8

type DesktopRights struct {
	Data     DataRights `json:"data,omitzero"`
	Audio    bool       `json:"audio,omitempty"`
	Monitors uint8      `json:"monitors,omitempty"`
}
type HostFeatures struct {
	DataVersion  uint8 `json:"dataVersion,omitempty"`
	MediaVersion uint8 `json:"mediaVersion,omitempty"`
	MonitorCount uint8 `json:"monitorCount,omitempty"`
}

func (f HostFeatures) supports(p DesktopRights) bool {
	return (p.Data == (DataRights{}) || f.DataVersion == 1) && (!p.Audio || f.MediaVersion == 1) &&
		(p.Monitors == 0 || (f.MediaVersion == 1 && p.Monitors >= 2 && p.Monitors <= maxMonitors && p.Monitors == f.MonitorCount))
}

type hostPresence struct {
	until    time.Time
	features HostFeatures
}

// VideoSettings are viewer preferences and may change on each authenticated poll.
type VideoSettings struct {
	Quality  string `json:"quality,omitempty"`
	FPS      uint8  `json:"fps,omitempty"`
	MaxKbps  uint16 `json:"maxKbps,omitempty"`
	Software bool   `json:"software,omitempty"`
}

func (v VideoSettings) valid() bool {
	switch v.FPS {
	case 0, 10, 15, 20, 24, 30:
	default:
		return false
	}
	switch v.MaxKbps {
	case 0, 500, 750, 1000, 1500, 2000, 2500, 3000, 4000:
	default:
		return false
	}
	return v.Quality == "" || v.Quality == "economy" || v.Quality == "detail"
}

type desktopExchange struct {
	directOnly                                 bool
	video                                      VideoSettings
	rights                                     DesktopRights
	mediaVersion                               uint8
	encoder                                    string
	muted, audioUnavailable                    bool
	monitor, shownMonitor                      uint8
	offerHash                                  [32]byte
	device, login, scope                       string
	consentBy, negotiateBy, browserBy, agentBy time.Time
	steadyAfter                                time.Time
	local, remote                              []candidate
	established, connected                     bool
	restart                                    desktopRestart
}

func (d *desktopExchange) deadline() time.Time {
	if d.agentBy.IsZero() {
		return sooner(d.consentBy, d.browserBy)
	}
	limit := sooner(d.browserBy, d.agentBy)
	if !d.established {
		limit = sooner(limit, d.negotiateBy)
	}
	if !d.restart.until.IsZero() {
		limit = sooner(limit, d.restart.until)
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
	PollAfterMillis int    `json:"pollAfterMs,omitempty"`
	RelayPressure   uint32 `json:"relayPressure,omitempty"`
	RestartCapable  bool   `json:"restartCapable,omitempty"`
	ICEGeneration   uint8  `json:"iceGeneration,omitempty"`
	DirectOnly      bool   `json:"directOnly,omitempty"`
	DesktopRights
	MediaVersion uint8  `json:"mediaVersion,omitempty"`
	Encoder      string `json:"encoder,omitempty"`
	Monitor      uint8  `json:"monitor,omitempty"`
	VideoSettings
	AudioMuted       bool        `json:"audioMuted,omitempty"`
	AudioUnavailable bool        `json:"audioUnavailable,omitempty"`
	ID               string      `json:"id"`
	Scope            string      `json:"scope"`
	Phase            string      `json:"phase"`
	Offer            string      `json:"offer,omitempty"`
	Answer           string      `json:"answer,omitempty"`
	Candidates       []candidate `json:"candidates,omitempty"`
	LeaseMillis      int64       `json:"leaseMs,omitempty"`
}

func (s *signalStore) deleteDesktop(id string) {
	if v, ok := s.items[id]; ok && v.desktop != nil {
		v.timer.Stop()
		d := v.desktop
		delete(s.byDevice, d.device)
		delete(s.byLogin[d.login], id)
		if len(s.byLogin[d.login]) == 0 {
			delete(s.byLogin, d.login)
		}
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
		s.deleteDesktop(s.byDevice[id])
		return
	}
	for key := range s.byLogin[id] {
		s.deleteDesktop(key)
	}
}
func (s *signalStore) desktopExists(id string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	return s.items[id].desktop != nil
}
func (s *signalStore) desktopRights(id string) (DesktopRights, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	if d := s.items[id].desktop; d != nil {
		return d.rights, true
	}
	return DesktopRights{}, false
}
func (s *signalStore) desktopReplayMatches(id, offer string, rights DesktopRights, directOnly bool) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	d := s.items[id].desktop
	return d != nil && d.rights == rights && d.directOnly == directOnly && d.offerHash == sha256.Sum256([]byte(offer))
}
func (s *signalStore) desktopICEPolicy(id string) (expires time.Time, directOnly, ok bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	v := s.items[id]
	return v.Expires, v.desktop != nil && v.desktop.directOnly, v.desktop != nil
}
func (s *signalStore) desktopPresence(device string) (bool, HostFeatures) {
	s.mu.Lock()
	defer s.mu.Unlock()
	host := s.presence[device]
	if !host.until.After(time.Now()) {
		return false, HostFeatures{}
	}
	return true, host.features
}
func (s *signalStore) timerDesktop(id string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	if v := s.items[id]; v.desktop != nil {
		now := time.Now()
		next := sooner(v.Expires, v.desktop.deadline())
		if !v.desktop.negotiateBy.IsZero() && now.Before(v.desktop.negotiateBy) {
			next = sooner(next, v.desktop.negotiateBy)
		} else if v.desktop.established {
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
	s.expire(g.ID)
	if _, exists := s.items[g.ID]; exists {
		return 409
	}
	if id, ok := s.byDevice[g.DeviceID]; ok {
		s.expire(id)
	}
	for id := range s.byLogin[login] {
		s.expire(id)
	}
	now := time.Now()
	if !s.presence[g.DeviceID].until.After(now) {
		return 503
	}
	if !g.Data.valid(g.Scope) || !s.presence[g.DeviceID].features.supports(g.DesktopRights) {
		return 422
	}
	if _, busy := s.byDevice[g.DeviceID]; busy {
		return 409
	}
	if len(s.byLogin[login]) >= 4 || s.full(true) {
		return 429
	}
	if s.byDevice == nil {
		s.byDevice = make(map[string]string)
		s.byLogin = make(map[string]map[string]struct{})
	}
	if s.byLogin[login] == nil {
		s.byLogin[login] = make(map[string]struct{})
	}
	s.byDevice[g.DeviceID] = g.ID
	s.byLogin[login][g.ID] = struct{}{}
	if s.items == nil {
		s.items = make(map[string]exchange)
	}
	d := &desktopExchange{directOnly: g.DirectOnly, rights: g.DesktopRights, mediaVersion: s.presence[g.DeviceID].features.MediaVersion, device: g.DeviceID, login: login, scope: g.Scope, offerHash: sha256.Sum256([]byte(offer)),
		consentBy: now.Add(desktopApproval), browserBy: now.Add(desktopLease)}
	v := exchange{Offer: offer, Expires: g.Expires, desktop: d}
	d.restart.viewer = transportIdentity(offer)
	v.timer = time.AfterFunc(time.Until(d.deadline()), func() { s.timerDesktop(g.ID) })
	s.items[g.ID] = v
	return 201
}

// Discovery is authenticated and returns only this device's current pending request.
func (s *signalStore) discover(device string, features HostFeatures) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now()
	if !now.Before(s.nextPresenceSweep) {
		for id, host := range s.presence {
			// A pending consent can outlive presence. Keep its slot reserved
			// so approval cannot overflow maxHosts or lose advertised features.
			if _, reserved := s.byDevice[id]; !reserved && !host.until.After(now) {
				delete(s.presence, id)
			}
		}
		s.nextPresenceSweep = now.Add(time.Second)
	}
	if s.presence == nil {
		s.presence = make(map[string]hostPresence)
	}
	if _, ok := s.presence[device]; ok || len(s.presence) < maxHosts {
		s.presence[device] = hostPresence{now.Add(desktopLease), features}
	}
	if id, ok := s.byDevice[device]; ok {
		s.expire(id)
		if d := s.items[id].desktop; d != nil && d.agentBy.IsZero() && features.supports(d.rights) {
			return id
		}
	}
	return ""
}

func validDesktopSDP(raw, scope string, answer, audio bool) bool {
	if len(raw) == 0 || len(raw) > maxSDP || (scope != "view" && scope != "control") {
		return false
	}
	var desc sdp.SessionDescription
	if desc.Unmarshal([]byte(raw)) != nil {
		return false
	}
	m := desc.MediaDescriptions
	direction := "recvonly"
	if answer {
		direction = "sendonly"
	}
	track := func(index int, kind, codec string) bool {
		if index >= len(m) {
			return false
		}
		media := m[index]
		if media.MediaName.Media != kind || media.MediaName.Port.Value == 0 || strings.Join(media.MediaName.Protos, "/") != "UDP/TLS/RTP/SAVPF" || !hasDTLSICE(&desc, media) {
			return false
		}
		if _, ok := media.Attribute(direction); !ok {
			return false
		}
		for _, opposite := range []string{"inactive", "sendrecv", "sendonly", "recvonly"} {
			if _, ok := media.Attribute(opposite); ok && opposite != direction {
				return false
			}
		}
		for _, attr := range media.Attributes {
			if attr.Key == "rtpmap" && strings.HasSuffix(strings.ToUpper(attr.Value), " "+codec) {
				return true
			}
		}
		return false
	}
	if !track(0, "video", "H264/90000") {
		return false
	}
	next := 1
	if audio {
		if !track(next, "audio", "OPUS/48000/2") {
			return false
		}
		next++
	}
	if scope == "control" {
		if next >= len(m) {
			return false
		}
		app := m[next]
		port, _ := app.Attribute("sctp-port")
		if app.MediaName.Media != "application" || app.MediaName.Port.Value == 0 || strings.Join(app.MediaName.Protos, "/") != "UDP/DTLS/SCTP" || strings.Join(app.MediaName.Formats, " ") != "webrtc-datachannel" || port != "5000" {
			return false
		}
		next++
	}
	return next == len(m)
}

type desktopUpdate struct {
	RestartCapable bool   `json:"restartCapable,omitempty"`
	ICEGeneration  uint8  `json:"iceGeneration,omitempty"`
	RestartSDP     string `json:"restartSdp,omitempty"`
	DesktopRights
	Encoder string `json:"encoder,omitempty"`
	Monitor uint8  `json:"monitor,omitempty"`
	VideoSettings
	AudioMuted       bool        `json:"audioMuted,omitempty"`
	AudioUnavailable bool        `json:"audioUnavailable,omitempty"`
	Answer           string      `json:"answer,omitempty"`
	Connected        bool        `json:"connected,omitempty"`
	Candidates       []candidate `json:"candidates,omitempty"`
}

func (u desktopUpdate) valid(agent bool) bool {
	if (u.RestartCapable && (!agent || u.Answer == "")) ||
		(u.Answer != "" && u.ICEGeneration != 0) ||
		(u.RestartSDP != "" && (u.ICEGeneration == 0 || u.Connected || len(u.Candidates) != 0)) {
		return false
	}
	if u.DesktopRights != (DesktopRights{}) && u.Answer == "" {
		return false
	}
	if (agent && (u.VideoSettings != (VideoSettings{}) || u.AudioMuted)) || (!agent && (u.AudioUnavailable || u.Encoder != "")) ||
		(u.Encoder != "" && u.Encoder != "hardware" && u.Encoder != "software") ||
		!u.VideoSettings.valid() {
		return false
	}
	if (!agent && (u.Answer != "" || u.Connected)) || (u.Answer != "" && len(u.Candidates) != 0) || len(u.Candidates) > 8 {
		return false
	}
	for _, c := range u.Candidates {
		if len(c.Candidate) > 512 || !strings.HasPrefix(c.Candidate, "candidate:") || len(c.Mid) > 16 || c.Index > 2 ||
			strings.ContainsFunc(c.Candidate+c.Mid, func(r rune) bool { return r < 32 || r > 126 || r == '"' || r == '\\' }) {
			return false
		}
	}
	return true
}

func (s *signalStore) exchangeDesktop(id string, agent bool, update desktopUpdate) (desktopSnapshot, int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.expire(id)
	v := s.items[id]
	d := v.desktop
	if d == nil {
		return desktopSnapshot{}, 404
	}
	now := time.Now()
	if !update.valid(agent) || (update.Answer != "" && (!agent || d.rights != update.DesktopRights)) ||
		((update.AudioMuted || update.AudioUnavailable) && !d.rights.Audio) || ((update.VideoSettings != (VideoSettings{}) || update.Encoder != "") && d.mediaVersion != 1) {
		return desktopSnapshot{}, 403
	}
	if (update.Monitor != 0 && (update.Monitor >= d.rights.Monitors || !d.established)) ||
		(agent && update.Monitor != d.monitor && update.Monitor != d.shownMonitor) ||
		(!agent && d.monitor != d.shownMonitor && update.Monitor != d.monitor) {
		return desktopSnapshot{}, 403
	}
	if agent && !d.agentBy.IsZero() && update.Answer != "" && v.Answer != update.Answer {
		return desktopSnapshot{}, 409
	}
	if agent && d.agentBy.IsZero() && update.Answer == "" && (update.Connected || len(update.Candidates) > 0) {
		return desktopSnapshot{}, 409
	}
	if !v.applyRestart(agent, &update, now) {
		return desktopSnapshot{}, 409
	}
	if agent && update.Answer != "" && d.agentBy.IsZero() {
		v.Answer = update.Answer
		d.restart.host = transportIdentity(v.Answer)
		d.restart.enabled = update.RestartCapable && d.restart.host.valid() && d.restart.viewer.valid()
		d.agentBy = now.Add(desktopLease)
		d.negotiateBy = now.Add(desktopNegotiation)
	}
	s.items[id] = v
	if d.negotiateBy.IsZero() || now.Before(d.negotiateBy) {
		dst := &d.local
		if agent {
			dst = &d.remote
		}
		next := *dst
		for _, c := range update.Candidates {
			if (c.Index >= 1 && d.scope != "control" && !d.rights.Audio) || (c.Index >= 2 && (d.scope != "control" || !d.rights.Audio)) {
				return desktopSnapshot{}, 400
			}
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
		if !d.established || (update.Answer == "" && update.RestartSDP == "") {
			d.connected = update.Connected
			if d.connected {
				d.established = true
				d.restart.until = time.Time{}
			}
		}
		d.audioUnavailable = update.AudioUnavailable
		d.shownMonitor = update.Monitor
		d.encoder = update.Encoder
		s.presence[d.device] = hostPresence{d.agentBy, s.presence[d.device].features}
	} else if !agent {
		d.browserBy = now.Add(desktopLease)
		d.video = update.VideoSettings
		d.muted = update.AudioMuted
		d.monitor = update.Monitor
	}
	snap := desktopSnapshot{
		RestartCapable: d.restart.enabled || (agent && d.agentBy.IsZero() && d.restart.viewer.valid()),
		ICEGeneration:  d.restart.generation,
		DesktopRights:  d.rights, MediaVersion: d.mediaVersion, Encoder: d.encoder,
		DirectOnly: d.directOnly, VideoSettings: d.video, AudioMuted: d.muted, AudioUnavailable: d.audioUnavailable,
		ID: id, Scope: d.scope, Phase: "awaiting-approval",
	}
	if !d.agentBy.IsZero() {
		snap.Phase = "connecting"
		if d.connected {
			snap.Phase = "active"
		} else if d.established && !agent {
			snap.Phase = "recovering"
		}
		snap.LeaseMillis = time.Until(sooner(v.Expires, d.deadline())).Milliseconds()
	}
	// The ICE retention window is independent of polling. Keep fast polling
	// until the connection and any new candidates or display changes settle.
	if !d.connected || !d.restart.until.IsZero() || d.monitor != d.shownMonitor || len(update.Candidates) > 0 {
		d.steadyAfter = time.Time{}
	} else if d.steadyAfter.IsZero() {
		d.steadyAfter = now.Add(3 * time.Second)
	} else if !now.Before(d.steadyAfter) && snap.LeaseMillis >= 4000 {
		snap.PollAfterMillis = 1100
	}
	if agent {
		snap.Monitor = d.monitor
		snap.Offer = v.Offer
		snap.Candidates = append([]candidate(nil), d.local...)
	} else {
		snap.Monitor = d.shownMonitor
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
		ID         string `json:"id"`
		Device     string `json:"deviceId"`
		Scope      string `json:"scope"`
		Offer      string `json:"offer"`
		DirectOnly bool   `json:"directOnly,omitempty"`
		DesktopRights
	}
	if !decode(w, r, &body) {
		return
	}
	if body.Monitors == 1 || body.Monitors > maxMonitors || !body.Data.valid(body.Scope) || !uuidText.MatchString(body.ID) || !uuidText.MatchString(body.Device) || (body.Scope != "view" && body.Scope != "control") || !validDesktopSDP(body.Offer, body.Scope, false, body.Audio) {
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
	err = tx.QueryRow(r.Context(), `SELECT id::text,COALESCE(local_device_id=$2::uuid,false) FROM auth_sessions WHERE id=$1 AND revoked_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE`, p.ID, body.Device).Scan(&login, &local)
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
	err = tx.QueryRow(r.Context(), `SELECT id::text FROM devices WHERE id=$1::uuid AND account_id=$2 AND revoked_at IS NULL FOR UPDATE`, body.Device, p.Account).Scan(&device)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	g := Grant{DirectOnly: body.DirectOnly, DesktopRights: body.DesktopRights, ID: body.ID, DeviceID: device, Scope: body.Scope, Kind: "desktop", Active: true}
	err = tx.QueryRow(r.Context(), `INSERT INTO connection_grants(id,account_id,auth_session_id,device_id,scope,expires_at,kind)
	VALUES($1,$2,$3,$4,$5,clock_timestamp()+interval '30 minutes','desktop') ON CONFLICT(id) DO NOTHING RETURNING expires_at`, g.ID, p.Account, login, device, g.Scope).Scan(&g.Expires)
	if errors.Is(err, pgx.ErrNoRows) {
		err = tx.QueryRow(r.Context(), `SELECT expires_at FROM connection_grants WHERE id=$1 AND auth_session_id=$2 AND device_id=$3 AND scope=$4 AND kind='desktop' AND revoked_at IS NULL AND expires_at>clock_timestamp()`, g.ID, login, device, g.Scope).Scan(&g.Expires)
		if errors.Is(err, pgx.ErrNoRows) || (err == nil && !a.signals.desktopReplayMatches(g.ID, body.Offer, body.DesktopRights, body.DirectOnly)) {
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
		if code == 422 {
			reason = "host_data_unavailable"
		}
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

// A renewal reads the caller, both live participants and the grant in one
// statement. A left join distinguishes an invalid identity from an ended grant.
// Discovery has already authenticated its device in the same request.
func (a *API) authorizeDesktop(w http.ResponseWriter, r *http.Request, id string, agent bool, discovered string) (string, string, bool) {
	column := "g.auth_session_id"
	lookup := "SELECT id FROM auth_sessions WHERE token_hash=$2 AND revoked_at IS NULL AND expires_at>clock_timestamp()"
	var key any
	if agent {
		column = "g.device_id"
		if discovered != "" {
			lookup = "SELECT $2::uuid AS id"
			key = discovered
		} else {
			token, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
			if !ok || !validToken(token) {
				fail(w, 401, "unauthenticated")
				return "", "", false
			}
			lookup = "SELECT id FROM devices WHERE token_hash=$2 AND revoked_at IS NULL"
			key = digest(token)
		}
	} else {
		c, err := r.Cookie(cookieName)
		if err != nil || !validToken(c.Value) {
			fail(w, 401, "unauthenticated")
			return "", "", false
		}
		key = digest(c.Value)
	}
	var grant any
	if uuidText.MatchString(id) {
		grant = id
	}
	var principal, scope, reason string
	var valid bool
	err := a.db.QueryRow(r.Context(), `SELECT p.id::text, COALESCE(g.scope,''), COALESCE(g.revoked_at IS NULL AND g.expires_at>clock_timestamp(),false), COALESCE(g.end_reason,'')
 FROM (`+lookup+`) p
 LEFT JOIN (connection_grants g
 JOIN devices d ON d.id=g.device_id AND d.account_id=g.account_id
 JOIN auth_sessions s ON s.id=g.auth_session_id AND s.account_id=g.account_id)
 ON g.id=$1::uuid AND `+column+`=p.id AND g.kind='desktop'
 AND s.local_device_id IS DISTINCT FROM g.device_id
 AND d.revoked_at IS NULL AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp()`, grant, key).Scan(&principal, &scope, &valid, &reason)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return "", "", false
	}
	if err != nil {
		internal(w, err)
		return "", "", false
	}
	if !valid {
		if reason == "denied" && !agent {
			fail(w, 403, "desktop_denied")
		} else {
			fail(w, 404, "desktop_ended")
		}
		return "", "", false
	}
	return principal, scope, true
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
	var hello HostFeatures
	if !decode(w, r, &hello) {
		return
	}
	if hello.DataVersion > 1 || hello.MediaVersion > 1 || hello.MonitorCount > maxMonitors || (hello.MonitorCount != 0 && hello.MediaVersion != 1) {
		fail(w, 400, "invalid_data_version")
		return
	}
	id := a.signals.discover(device, hello)
	if id == "" {
		w.WriteHeader(204)
		return
	}
	if _, _, ok = a.authorizeDesktop(w, r, id, true, device); !ok {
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
		id := chi.URLParam(r, "id")
		principal, scope, ok := a.authorizeDesktop(w, r, id, agent, "")
		if !ok {
			return
		}
		var u desktopUpdate
		if !decode(w, r, &u) {
			return
		}
		if !u.valid(agent) || (u.Answer != "" && !validDesktopSDP(u.Answer, scope, true, u.Audio)) {
			fail(w, 400, "invalid_desktop_signal")
			return
		}
		if u.Answer != "" {
			// Audit consent only from the authenticated, selected host. A failed write never activates the exchange.
			rights, exists := a.signals.desktopRights(id)
			if !exists {
				fail(w, 404, "desktop_ended")
				return
			}
			if u.DesktopRights != rights {
				fail(w, 403, "data_consent_mismatch")
				return
			}
			tag, err := a.db.Exec(r.Context(), `UPDATE connection_grants SET approved_at=COALESCE(approved_at,clock_timestamp()) WHERE id=$1::uuid AND device_id=$2 AND kind='desktop' AND revoked_at IS NULL AND expires_at>clock_timestamp()`, id, principal)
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
		if !agent && !snap.DirectOnly {
			snap.RelayPressure = a.relayPressure.Load()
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
		if !uuidText.MatchString(id) {
			fail(w, 404, "not_found")
			return
		}
		column, before, after := "auth_session_id", "closed", "closed"
		if agent {
			column, before, after = "device_id", "denied", "host_stopped"
		}
		tag, err := a.db.Exec(r.Context(), `UPDATE connection_grants SET revoked_at=COALESCE(revoked_at,clock_timestamp()),
		end_reason=COALESCE(end_reason,CASE WHEN approved_at IS NULL THEN $3 ELSE $4 END)
		WHERE id=$1::uuid AND `+column+`=$2 AND kind='desktop'`, id, principal, before, after)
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
