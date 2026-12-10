package identity

import (
	"errors"
	"net/http"
	"sync"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
)

func validInstallation(value string) bool {
	if len(value) != 64 {
		return false
	}
	for _, c := range value {
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}

type browserProof struct {
	device string
	until  time.Time
}
type browserProofStore struct {
	mu    sync.Mutex
	items map[string]browserProof
}

func (s *browserProofStore) put(key, device string, now time.Time) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.items == nil {
		s.items = make(map[string]browserProof)
	}
	for k, v := range s.items {
		if !now.Before(v.until) {
			delete(s.items, k)
		}
	}
	if len(s.items) >= 256 {
		return false
	}
	s.items[key] = browserProof{device, now.Add(time.Minute)}
	return true
}

func (s *browserProofStore) take(key string, now time.Time) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	v := s.items[key]
	delete(s.items, key)
	if !now.Before(v.until) {
		return ""
	}
	return v.device
}

func (a *API) issueBrowserProof(w http.ResponseWriter, r *http.Request) {
	if !a.claimLimit.Allow() {
		fail(w, 429, "rate_limited")
		return
	}
	device, ok := a.devicePrincipal(w, r)
	if !ok {
		return
	}
	token, hash, err := newToken()
	if err != nil {
		internal(w, err)
		return
	}
	if !a.browserProofs.put(string(hash), device, time.Now()) {
		fail(w, 429, "rate_limited")
		return
	}
	respond(w, 200, map[string]string{"proof": token})
}

func (a *API) markBrowserDevice(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	var body struct {
		Proof string `json:"proof"`
	}
	if !decode(w, r, &body) {
		return
	}
	if !validToken(body.Proof) {
		fail(w, 400, "browser_proof_invalid")
		return
	}
	device := a.browserProofs.take(string(digest(body.Proof)), time.Now())
	if device == "" {
		fail(w, 404, "browser_proof_invalid")
		return
	}
	tag, err := a.db.Exec(r.Context(), `UPDATE auth_sessions s SET local_device_id=d.id FROM devices d
	WHERE s.id=$1 AND s.account_id=$2 AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp()
	AND d.id=$3 AND d.account_id=s.account_id AND d.revoked_at IS NULL`, p.ID, p.Account, device)
	if err != nil {
		internal(w, err)
		return
	}
	if tag.RowsAffected() != 1 {
		fail(w, 404, "browser_proof_invalid")
		return
	}
	w.WriteHeader(204)
}

func (a *API) deleteRevokedDevice(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	var id string
	err = tx.QueryRow(r.Context(), `SELECT id::text FROM devices WHERE id::text=$1 AND account_id=$2 AND revoked_at IS NOT NULL FOR UPDATE`, chi.URLParam(r, "id"), p.Account).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	if _, err = tx.Exec(r.Context(), `DELETE FROM connection_grants WHERE account_id=$1 AND device_id=$2`, p.Account, id); err != nil {
		internal(w, err)
		return
	}
	if _, err = tx.Exec(r.Context(), `DELETE FROM devices WHERE account_id=$1 AND id=$2`, p.Account, id); err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	a.signals.dropParticipant(id, true)
	w.WriteHeader(204)
}

func (a *API) hideGrant(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	id := chi.URLParam(r, "id")
	var active bool
	var kind string
	err = tx.QueryRow(r.Context(), `SELECT g.kind,(g.revoked_at IS NULL AND g.expires_at>clock_timestamp() AND d.revoked_at IS NULL AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp()) FROM connection_grants g JOIN devices d ON d.id=g.device_id JOIN auth_sessions s ON s.id=g.auth_session_id WHERE g.id::text=$1 AND g.account_id=$2 AND g.hidden_at IS NULL FOR UPDATE OF g`, id, p.Account).Scan(&kind, &active)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	if active && (kind != "desktop" || a.signals.desktopExists(id)) {
		fail(w, 409, "grant_active")
		return
	}
	if _, err = tx.Exec(r.Context(), `UPDATE connection_grants SET hidden_at=clock_timestamp(),revoked_at=COALESCE(revoked_at,clock_timestamp()) WHERE id::text=$1 AND account_id=$2`, id, p.Account); err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	w.WriteHeader(204)
}
