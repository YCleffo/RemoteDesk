package identity

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"runtime"
	"strings"
	"sync/atomic"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"
	"golang.org/x/crypto/bcrypt"
	"golang.org/x/time/rate"
)

const cookieName = "remotedesk_session"

type API struct {
	relayMeasured    atomic.Bool
	loginRejected    atomic.Uint64
	relayPressure    atomic.Uint32
	relayUtilization atomic.Uint32
	signalWaitSlots  chan struct{}
	signals          signalStore
	browserProofs    browserProofStore
	desktopICE       DesktopICE
	db               *pgxpool.Pool
	registration     bool
	secure           bool
	origins          map[string]bool
	authLimit        *rate.Limiter
	loginLimits      loginLimits
	claimLimit       *rate.Limiter
	passwordSlots    chan struct{}
	dummyHash        []byte
}
type principal struct {
	ID      string
	Account string
	Email   string
}

func New(db *pgxpool.Pool, secure bool, origins []string, registration bool) *API {
	allowed := make(map[string]bool)
	for _, o := range origins {
		if o != "" {
			allowed[o] = true
		}
	}
	dummy, err := bcrypt.GenerateFromPassword([]byte("not-a-real-account-password"), 12)
	if err != nil {
		panic(err)
	}
	slots := min(8, max(1, runtime.GOMAXPROCS(0)/2))
	return &API{
		registration: registration, signalWaitSlots: make(chan struct{}, 64), db: db, secure: secure, origins: allowed,
		authLimit:     rate.NewLimiter(rate.Limit(slots*2), max(8, slots*2)),
		claimLimit:    rate.NewLimiter(rate.Limit(slots*5), max(10, slots*5)),
		passwordSlots: make(chan struct{}, slots), dummyHash: dummy,
	}
}

func (a *API) RegistrationEnabled() bool { return a.registration }

func (a *API) Routes(r chi.Router) {
	r.Group(func(r chi.Router) {
		r.Use(a.mutationGuard)
		if a.registration {
			r.Post("/auth/register", a.register)
		}
		r.Post("/auth/login", a.login)
		r.Post("/auth/logout", a.logout)
		r.Get("/auth/me", a.me)
		r.Get("/devices", a.devices)
		r.Post("/agent/browser-proof", a.issueBrowserProof)
		r.Post("/browser/device", a.markBrowserDevice)
		r.Post("/enrollments", a.enrollment)
		r.Delete("/enrollments/{id}", a.cancelEnrollment)
		r.Post("/devices/claim", a.claim)
		r.Get("/agent/me", a.agentMe)
		r.Delete("/devices/{id}", a.revokeDevice)
		r.Delete("/devices/{id}/record", a.deleteRevokedDevice)
		r.Get("/grants", a.grants)
		r.Post("/grants", a.grant)
		r.Delete("/grants/{id}", a.revokeGrant)
		r.Delete("/grants/{id}/history", a.hideGrant)
		r.Post("/signaling/{id}/offer", a.signalOffer)
		r.Get("/signaling/{id}", a.signalGet(false))
		r.Delete("/signaling/{id}", a.signalDelete(false))
		r.Get("/agent/signaling/{id}", a.signalGet(true))
		r.Post("/agent/signaling/{id}/answer", a.signalAnswer)
		r.Delete("/agent/signaling/{id}", a.signalDelete(true))
		a.desktopRoutes(r)
	})
}

func respond(w http.ResponseWriter, code int, data any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(data)
}
func fail(w http.ResponseWriter, code int, msg string) {
	respond(w, code, map[string]string{"error": msg})
}
func internal(w http.ResponseWriter, err error) {
	slog.Error("identity operation failed", "type", fmt.Sprintf("%T", err))
	fail(w, 500, "internal_error")
}
func decode(w http.ResponseWriter, r *http.Request, v any) bool {
	if strings.Split(r.Header.Get("Content-Type"), ";")[0] != "application/json" {
		fail(w, 415, "json_required")
		return false
	}
	r.Body = http.MaxBytesReader(w, r.Body, 8192)
	d := json.NewDecoder(r.Body)
	d.DisallowUnknownFields()
	if err := d.Decode(v); err != nil {
		fail(w, 400, "invalid_json")
		return false
	}
	if err := d.Decode(new(any)); err != io.EOF {
		fail(w, 400, "invalid_json")
		return false
	}
	return true
}
func (a *API) mutationGuard(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != "GET" && r.Method != "HEAD" {
			origin := r.Header.Get("Origin")
			if (origin != "" && !a.origins[origin]) || r.Header.Get("X-RemoteDesk-Request") != "1" {
				fail(w, 403, "request_origin_denied")
				return
			}
		}
		next.ServeHTTP(w, r)
	})
}
func (a *API) auth(w http.ResponseWriter, r *http.Request) (principal, bool) {
	var p principal
	c, err := r.Cookie(cookieName)
	if err != nil || !validToken(c.Value) {
		fail(w, 401, "unauthenticated")
		return p, false
	}
	err = a.db.QueryRow(r.Context(), `SELECT s.id::text,u.id::text,u.email FROM auth_sessions s JOIN accounts u ON u.id=s.account_id WHERE s.token_hash=$1 AND s.revoked_at IS NULL AND s.expires_at>now()`, digest(c.Value)).Scan(&p.ID, &p.Account, &p.Email)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return p, false
	}
	if err != nil {
		internal(w, err)
		return p, false
	}
	return p, true
}
func (a *API) cookie(w http.ResponseWriter, token string, maxAge int) {
	http.SetCookie(w, &http.Cookie{Name: cookieName, Value: token, Path: "/api/v1", HttpOnly: true, Secure: a.secure, SameSite: http.SameSiteStrictMode, MaxAge: maxAge})
}
func (a *API) issue(w http.ResponseWriter, r *http.Request, tx pgx.Tx, account, email string) {
	var locked string
	err := tx.QueryRow(r.Context(), "SELECT id::text FROM accounts WHERE id=$1 FOR UPDATE", account).Scan(&locked)
	if err != nil {
		internal(w, err)
		return
	}
	var active int
	err = tx.QueryRow(r.Context(), "SELECT count(*) FROM auth_sessions WHERE account_id=$1 AND revoked_at IS NULL AND expires_at>clock_timestamp()", account).Scan(&active)
	if err != nil {
		internal(w, err)
		return
	}
	if active >= 16 {
		fail(w, 429, "session_limit")
		return
	}
	token, hash, err := newToken()
	if err != nil {
		internal(w, err)
		return
	}
	_, err = tx.Exec(r.Context(), `INSERT INTO auth_sessions(account_id,token_hash,expires_at) VALUES($1,$2,clock_timestamp()+interval '24 hours')`, account, hash)
	if err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	a.cookie(w, token, 86400)
	respond(w, 200, map[string]string{"id": account, "email": email})
}

type credentials struct {
	Email    string `json:"email"`
	Password string `json:"password"`
}

func (a *API) passwordSlot(w http.ResponseWriter, email string) bool {
	if !a.loginLimits.allow(email, time.Now(), a.authLimit) {
		a.loginRejected.Add(1)
		fail(w, 429, "rate_limited")
		return false
	}
	select {
	case a.passwordSlots <- struct{}{}:
		return true
	default:
		a.loginRejected.Add(1)
		fail(w, 429, "rate_limited")
		return false
	}
}
func (a *API) register(w http.ResponseWriter, r *http.Request) {
	var c credentials
	if !decode(w, r, &c) {
		return
	}
	email, ok := normalizeEmail(c.Email)
	if !ok || !validPassword(c.Password) {
		fail(w, 400, "invalid_credentials")
		return
	}
	if !a.passwordSlot(w, email) {
		return
	}
	defer func() { <-a.passwordSlots }()
	hash, err := bcrypt.GenerateFromPassword([]byte(c.Password), 12)
	if err != nil {
		internal(w, err)
		return
	}
	var id string
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	err = tx.QueryRow(r.Context(), `INSERT INTO accounts(email,password_hash) VALUES($1,$2) RETURNING id::text`, email, string(hash)).Scan(&id)
	var pgErr *pgconn.PgError
	if errors.As(err, &pgErr) && pgErr.Code == "23505" {
		fail(w, 409, "account_unavailable")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	a.issue(w, r, tx, id, email)
}
func (a *API) login(w http.ResponseWriter, r *http.Request) {
	var c credentials
	if !decode(w, r, &c) {
		return
	}
	email, ok := normalizeEmail(c.Email)
	if !ok || !validPassword(c.Password) {
		fail(w, 401, "invalid_credentials")
		return
	}
	if !a.passwordSlot(w, email) {
		return
	}
	defer func() { <-a.passwordSlots }()
	var id, hash string
	err := a.db.QueryRow(r.Context(), `SELECT id::text,password_hash FROM accounts WHERE email=$1`, email).Scan(&id, &hash)
	if err != nil && !errors.Is(err, pgx.ErrNoRows) {
		internal(w, err)
		return
	}
	candidate := []byte(hash)
	if errors.Is(err, pgx.ErrNoRows) {
		candidate = a.dummyHash
	}
	if bcrypt.CompareHashAndPassword(candidate, []byte(c.Password)) != nil || id == "" {
		fail(w, 401, "invalid_credentials")
		return
	}
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	a.issue(w, r, tx, id, email)
}
func (a *API) me(w http.ResponseWriter, r *http.Request) {
	if p, ok := a.auth(w, r); ok {
		respond(w, 200, map[string]string{"id": p.Account, "email": p.Email})
	}
}
func (a *API) logout(w http.ResponseWriter, r *http.Request) {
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
	if _, err = tx.Exec(r.Context(), "UPDATE auth_sessions SET revoked_at=clock_timestamp() WHERE id=$1 AND revoked_at IS NULL", p.ID); err != nil {
		internal(w, err)
		return
	}
	if _, err = tx.Exec(r.Context(), "UPDATE enrollments SET revoked_at=clock_timestamp() WHERE auth_session_id=$1 AND used_at IS NULL AND revoked_at IS NULL", p.ID); err != nil {
		internal(w, err)
		return
	}
	if _, err = tx.Exec(r.Context(), "UPDATE connection_grants SET revoked_at=clock_timestamp() WHERE auth_session_id=$1 AND revoked_at IS NULL", p.ID); err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	a.cookie(w, "", -1)
	a.signals.dropParticipant(p.ID, false)
	w.WriteHeader(204)
}

type Device struct {
	HostFeatures
	ID      string    `json:"id"`
	Name    string    `json:"name"`
	Created time.Time `json:"createdAt"`
	Revoked bool      `json:"revoked"`
	Online  bool      `json:"online"`
	Local   bool      `json:"local,omitempty"`
}

func (a *API) devices(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	rows, err := a.db.Query(r.Context(), `SELECT d.id::text,d.name,d.created_at,d.revoked_at IS NOT NULL,COALESCE(d.id=s.local_device_id,false) FROM devices d JOIN auth_sessions s ON s.id=$2 AND s.account_id=d.account_id WHERE d.account_id=$1 ORDER BY (d.revoked_at IS NOT NULL), d.created_at DESC LIMIT 200`, p.Account, p.ID)
	if err != nil {
		internal(w, err)
		return
	}
	defer rows.Close()
	list := make([]Device, 0)
	for rows.Next() {
		var d Device
		if err = rows.Scan(&d.ID, &d.Name, &d.Created, &d.Revoked, &d.Local); err != nil {
			internal(w, err)
			return
		}
		if !d.Revoked {
			d.Online, d.HostFeatures = a.signals.desktopPresence(d.ID)
		}
		list = append(list, d)
	}
	if err = rows.Err(); err != nil {
		internal(w, err)
		return
	}
	respond(w, 200, list)
}
func (a *API) enrollment(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	token, hash, err := newToken()
	if err != nil {
		internal(w, err)
		return
	}
	var id string
	var expires time.Time
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	var session string
	err = tx.QueryRow(r.Context(), "SELECT id::text FROM auth_sessions WHERE id=$1 AND revoked_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE", p.ID).Scan(&session)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	// One outstanding code per issuer; replacement is atomic.
	_, err = tx.Exec(r.Context(), "UPDATE enrollments SET revoked_at=clock_timestamp() WHERE auth_session_id=$1 AND used_at IS NULL AND revoked_at IS NULL", session)
	if err != nil {
		internal(w, err)
		return
	}
	err = tx.QueryRow(r.Context(), `INSERT INTO enrollments(account_id,auth_session_id,token_hash,expires_at) VALUES($1,$2,$3,clock_timestamp()+interval '5 minutes') RETURNING id::text,expires_at`, p.Account, session, hash).Scan(&id, &expires)
	if err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	respond(w, 201, map[string]any{"id": id, "code": token, "expiresAt": expires})
}
func (a *API) cancelEnrollment(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	tag, err := a.db.Exec(r.Context(), `UPDATE enrollments SET revoked_at=now() WHERE id::text=$1 AND account_id=$2 AND used_at IS NULL AND revoked_at IS NULL`, chi.URLParam(r, "id"), p.Account)
	if err != nil {
		internal(w, err)
		return
	}
	if tag.RowsAffected() == 0 {
		fail(w, 404, "not_found")
		return
	}
	w.WriteHeader(204)
}
func (a *API) claim(w http.ResponseWriter, r *http.Request) {
	if !a.claimLimit.Allow() {
		fail(w, 429, "rate_limited")
		return
	}
	var v struct {
		Code         string `json:"code"`
		Name         string `json:"name"`
		Installation string `json:"installation,omitempty"`
	}
	if !decode(w, r, &v) {
		return
	}
	v.Name = strings.TrimSpace(v.Name)
	if !validToken(v.Code) || !validDeviceName(v.Name) || (v.Installation != "" && !validInstallation(v.Installation)) {
		fail(w, 400, "invalid_enrollment")
		return
	}
	token, hash, err := newToken()
	if err != nil {
		internal(w, err)
		return
	}
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	var session string
	err = tx.QueryRow(r.Context(), `SELECT s.id::text FROM enrollments e JOIN auth_sessions s ON s.id=e.auth_session_id WHERE e.token_hash=$1 AND e.used_at IS NULL AND e.revoked_at IS NULL AND e.expires_at>clock_timestamp() AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp() FOR UPDATE OF s`, digest(v.Code)).Scan(&session)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "invalid_enrollment")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	var account, id string
	err = tx.QueryRow(r.Context(), `UPDATE enrollments SET used_at=now() WHERE token_hash=$1 AND auth_session_id=$2 AND used_at IS NULL AND revoked_at IS NULL AND expires_at>clock_timestamp() RETURNING account_id::text`, digest(v.Code), session).Scan(&account)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "invalid_enrollment")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	var installation []byte
	if v.Installation != "" {
		installation = digest(v.Installation)
		if previous, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer "); validToken(previous) {
			// Upgrade an existing enrollment without guessing from its display name.
			_, err = tx.Exec(r.Context(), `UPDATE devices d SET installation_hash=$1 WHERE d.token_hash=$2 AND d.account_id=$3 AND d.installation_hash IS NULL AND NOT EXISTS(SELECT 1 FROM devices WHERE account_id=$3 AND installation_hash=$1)`, installation, digest(previous), account)
			if err != nil {
				internal(w, err)
				return
			}
		}
	}
	err = tx.QueryRow(r.Context(), `INSERT INTO devices(account_id,name,token_hash,installation_hash) VALUES($1,$2,$3,$4)
	ON CONFLICT(account_id,installation_hash) DO UPDATE SET name=excluded.name,token_hash=excluded.token_hash,revoked_at=NULL RETURNING id::text`, account, v.Name, hash, installation).Scan(&id)
	if err != nil {
		internal(w, err)
		return
	}
	if _, err = tx.Exec(r.Context(), `UPDATE connection_grants SET revoked_at=clock_timestamp() WHERE account_id=$1 AND device_id=$2 AND revoked_at IS NULL`, account, id); err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	a.signals.dropParticipant(id, true)
	respond(w, 201, map[string]string{"id": id, "deviceToken": token})
}
func (a *API) agentMe(w http.ResponseWriter, r *http.Request) {
	token, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	if !ok || !validToken(token) {
		fail(w, 401, "unauthenticated")
		return
	}
	var d Device
	err := a.db.QueryRow(r.Context(), `SELECT id::text,name,created_at,false FROM devices WHERE token_hash=$1 AND revoked_at IS NULL`, digest(token)).Scan(&d.ID, &d.Name, &d.Created, &d.Revoked)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	d.Online, d.HostFeatures = a.signals.desktopPresence(d.ID)
	respond(w, 200, d)
}
func (a *API) revokeDevice(w http.ResponseWriter, r *http.Request) {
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
	err = tx.QueryRow(r.Context(), `UPDATE devices SET revoked_at=now() WHERE id::text=$1 AND account_id=$2 AND revoked_at IS NULL RETURNING id::text`, chi.URLParam(r, "id"), p.Account).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	if _, err = tx.Exec(r.Context(), "UPDATE connection_grants SET revoked_at=now() WHERE device_id=$1 AND revoked_at IS NULL", id); err != nil {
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

type Grant struct {
	DesktopRights
	DirectOnly bool      `json:"directOnly,omitempty"`
	ID         string    `json:"id"`
	DeviceID   string    `json:"deviceId"`
	Scope      string    `json:"scope"`
	Expires    time.Time `json:"expiresAt"`
	Created    time.Time `json:"createdAt,omitzero"`
	Active     bool      `json:"active"`
	Kind       string    `json:"kind,omitempty"`
}

func (a *API) grants(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	rows, err := a.db.Query(r.Context(), `SELECT g.id::text,g.device_id::text,g.scope,g.expires_at,(g.revoked_at IS NULL AND g.expires_at>now() AND d.revoked_at IS NULL AND s.revoked_at IS NULL AND s.expires_at>now()),g.kind,g.created_at FROM connection_grants g JOIN devices d ON d.id=g.device_id JOIN auth_sessions s ON s.id=g.auth_session_id WHERE g.account_id=$1 AND g.hidden_at IS NULL ORDER BY g.created_at DESC LIMIT 200`, p.Account)
	if err != nil {
		internal(w, err)
		return
	}
	defer rows.Close()
	list := make([]Grant, 0)
	for rows.Next() {
		var g Grant
		if err = rows.Scan(&g.ID, &g.DeviceID, &g.Scope, &g.Expires, &g.Active, &g.Kind, &g.Created); err != nil {
			internal(w, err)
			return
		}
		if g.Active && g.Kind == "desktop" {
			g.DesktopRights, g.Active = a.signals.desktopRights(g.ID)
		}
		list = append(list, g)
	}
	if err = rows.Err(); err != nil {
		internal(w, err)
		return
	}
	respond(w, 200, list)
}
func (a *API) grant(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	var v struct {
		DeviceID string `json:"deviceId"`
		Scope    string `json:"scope"`
	}
	if !decode(w, r, &v) {
		return
	}
	if v.Scope != "view" && v.Scope != "control" {
		fail(w, 400, "invalid_scope")
		return
	}
	tx, err := a.db.Begin(r.Context())
	if err != nil {
		internal(w, err)
		return
	}
	defer rollback(tx)
	var session string
	err = tx.QueryRow(r.Context(), `SELECT id::text FROM auth_sessions WHERE id=$1 AND revoked_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE`, p.ID).Scan(&session)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 401, "unauthenticated")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	var device string
	err = tx.QueryRow(r.Context(), `SELECT id::text FROM devices WHERE id::text=$1 AND account_id=$2 AND revoked_at IS NULL FOR UPDATE`, v.DeviceID, p.Account).Scan(&device)
	if errors.Is(err, pgx.ErrNoRows) {
		fail(w, 404, "not_found")
		return
	}
	if err != nil {
		internal(w, err)
		return
	}
	g := Grant{DeviceID: device, Scope: v.Scope, Active: true}
	err = tx.QueryRow(r.Context(), `INSERT INTO connection_grants(account_id,auth_session_id,device_id,scope,expires_at) VALUES($1,$2,$3,$4,clock_timestamp()+interval '2 minutes') RETURNING id::text,expires_at`, p.Account, session, device, v.Scope).Scan(&g.ID, &g.Expires)
	if err != nil {
		internal(w, err)
		return
	}
	if err = tx.Commit(r.Context()); err != nil {
		internal(w, err)
		return
	}
	respond(w, 201, g)
}
func (a *API) revokeGrant(w http.ResponseWriter, r *http.Request) {
	p, ok := a.auth(w, r)
	if !ok {
		return
	}
	tag, err := a.db.Exec(r.Context(), `UPDATE connection_grants SET revoked_at=now() WHERE id::text=$1 AND account_id=$2 AND revoked_at IS NULL`, chi.URLParam(r, "id"), p.Account)
	if err != nil {
		internal(w, err)
		return
	}
	if tag.RowsAffected() == 0 {
		fail(w, 404, "not_found")
		return
	}
	a.signals.dropDesktop(chi.URLParam(r, "id"))
	w.WriteHeader(204)
}
