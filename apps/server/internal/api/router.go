package api

import (
	"context"
	"encoding/json"
	"net/http"
	"time"

	"github.com/go-chi/chi/v5"
	"remotedesk.local/server/internal/config"
	"remotedesk.local/server/internal/identity"
)

type Status struct {
	Service      string `json:"service"`
	Status       string `json:"status"`
	Stage        string `json:"stage"`
	RemoteAccess bool   `json:"remoteAccess"`
}

const MaxRequests = 128
const requestDeadline = 12 * time.Second

func (m *traffic) guard(limit int) func(http.Handler) http.Handler {
	slots := make(chan struct{}, limit)
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			w.Header().Set("X-Content-Type-Options", "nosniff")
			w.Header().Set("Cache-Control", "no-store")
			w.Header().Set("Referrer-Policy", "no-referrer")
			w.Header().Set("X-Frame-Options", "DENY")
			w.Header().Set("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
			w.Header().Set("Permissions-Policy", "camera=(), microphone=(), geolocation=()")
			if !config.LocalHost(r.Host) {
				writeJSON(w, http.StatusForbidden, map[string]string{"error": "host_denied"})
				return
			}
			m.requests.Add(1)
			select {
			case slots <- struct{}{}:
				m.busy.Add(1)
				defer func() { m.busy.Add(-1); <-slots }()
			default:
				m.rejected.Add(1)
				w.Header().Set("Retry-After", "1")
				writeJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "busy"})
				return
			}
			// The existing JSON decoder also enforces its own 8 KiB limit.
			if r.ContentLength > 8192 {
				writeJSON(w, http.StatusRequestEntityTooLarge, map[string]string{"error": "body_too_large"})
				return
			}
			r.Body = http.MaxBytesReader(w, r.Body, 8192)
			ctx, cancel := context.WithTimeout(r.Context(), requestDeadline)
			defer cancel()
			next.ServeHTTP(w, r.WithContext(ctx))
		})
	}
}
func New(ident *identity.API, ready func(context.Context) error) http.Handler {
	r := chi.NewRouter()
	var m traffic
	r.Use(m.guard(MaxRequests))
	r.Get("/metrics", m.metrics(ident))
	r.Get("/healthz", func(w http.ResponseWriter, _ *http.Request) { writeJSON(w, 200, map[string]string{"status": "ok"}) })
	isReady := func(r *http.Request) bool {
		if ready == nil {
			return false
		}
		ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
		defer cancel()
		return ready(ctx) == nil
	}
	r.Get("/readyz", func(w http.ResponseWriter, r *http.Request) {
		if !isReady(r) {
			writeJSON(w, 503, map[string]string{"status": "unavailable"})
			return
		}
		writeJSON(w, 200, map[string]string{"status": "ok"})
	})
	r.Route("/api/v1", func(r chi.Router) {
		r.Get("/status", func(w http.ResponseWriter, r *http.Request) {
			if !isReady(r) {
				writeJSON(w, 503, map[string]string{"status": "unavailable"})
				return
			}
			if ident != nil && ident.RegistrationEnabled() {
				w.Header().Set("X-RemoteDesk-Registration", "enabled")
			} else {
				w.Header().Set("X-RemoteDesk-Registration", "disabled")
			}
			stage := "identity"
			if ident != nil {
				stage = "desktop"
			}
			writeJSON(w, 200, Status{"remotedesk", "ok", stage, ident != nil})
		})
		if ident != nil {
			ident.Routes(r)
		}
	})
	return r
}
func writeJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(v)
}
