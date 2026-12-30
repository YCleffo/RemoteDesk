package api

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"remotedesk.local/server/internal/identity"
)

func ready(context.Context) error { return nil }
func request(method, path string) *http.Request {
	return httptest.NewRequest(method, "http://127.0.0.1:8080"+path, nil)
}
func TestRegistrationPolicy(t *testing.T) {
	const origin = "https://desk.example.org"
	for _, tt := range []struct {
		enabled bool
		header  string
		code    int
	}{{false, "disabled", 404}, {true, "enabled", 415}} {
		h := New(identity.New(nil, true, []string{origin}, tt.enabled), ready)
		w := httptest.NewRecorder()
		h.ServeHTTP(w, request("GET", "/api/v1/status"))
		if w.Header().Get("X-RemoteDesk-Registration") != tt.header {
			t.Fatal("registration header mismatch")
		}
		w = httptest.NewRecorder()
		req := request("POST", "/api/v1/auth/register")
		req.Header.Set("Origin", origin)
		req.Header.Set("X-RemoteDesk-Request", "1")
		h.ServeHTTP(w, req)
		if w.Code != tt.code {
			t.Fatalf("registration route returned %d", w.Code)
		}
	}
}

func TestHealth(t *testing.T) {
	w := httptest.NewRecorder()
	New(nil, nil).ServeHTTP(w, request("GET", "/healthz"))
	if w.Code != 200 || w.Header().Get("Cache-Control") != "no-store" || w.Header().Get("X-Frame-Options") != "DENY" || w.Header().Get("Content-Security-Policy") == "" {
		t.Fatalf("unexpected health response: %d", w.Code)
	}
}
func TestRemoteAccessDisabled(t *testing.T) {
	w := httptest.NewRecorder()
	New(nil, ready).ServeHTTP(w, request("GET", "/api/v1/status"))
	var status Status
	if err := json.Unmarshal(w.Body.Bytes(), &status); err != nil {
		t.Fatal(err)
	}
	if w.Code != 200 || status.RemoteAccess || status.Stage != "identity" {
		t.Fatalf("unexpected status: %+v", status)
	}
}
func TestNoTransportEndpoint(t *testing.T) {
	w := httptest.NewRecorder()
	New(nil, ready).ServeHTTP(w, request("POST", "/api/v1/sessions"))
	if w.Code != 404 {
		t.Fatalf("expected 404, got %d", w.Code)
	}
}
func TestReadiness(t *testing.T) {
	for _, fn := range []func(context.Context) error{nil, func(ctx context.Context) error {
		if _, ok := ctx.Deadline(); !ok {
			t.Error("missing readiness deadline")
		}
		return errors.New("private database detail")
	}} {
		h := New(nil, fn)
		for _, path := range []string{"/readyz", "/api/v1/status"} {
			w := httptest.NewRecorder()
			h.ServeHTTP(w, request("GET", path))
			if w.Code != 503 || strings.Contains(w.Body.String(), "private") {
				t.Fatalf("unexpected readiness: %d %s", w.Code, w.Body.String())
			}
		}
	}
	w := httptest.NewRecorder()
	New(nil, ready).ServeHTTP(w, request("GET", "/readyz"))
	if w.Code != 200 {
		t.Fatal(w.Code)
	}
}
func TestHostAndSize(t *testing.T) {
	h := New(nil, ready)
	r := httptest.NewRequest("GET", "http://untrusted.example/healthz", nil)
	r.Header.Set("X-Forwarded-Host", "localhost")
	w := httptest.NewRecorder()
	h.ServeHTTP(w, r)
	if w.Code != 403 {
		t.Fatal(w.Code)
	}
	r = httptest.NewRequest("POST", "http://localhost/api/v1/status", strings.NewReader(strings.Repeat("x", 8193)))
	w = httptest.NewRecorder()
	h.ServeHTTP(w, r)
	if w.Code != 413 {
		t.Fatal(w.Code)
	}
}
func TestAdmissionLimit(t *testing.T) {
	entered := make(chan struct{})
	release := make(chan struct{})
	done := make(chan struct{})
	var stats traffic
	h := stats.guard(1)(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { close(entered); <-release; w.WriteHeader(204) }))
	go func() { defer close(done); h.ServeHTTP(httptest.NewRecorder(), request("GET", "/")) }()
	<-entered
	w := httptest.NewRecorder()
	h.ServeHTTP(w, request("GET", "/"))
	close(release)
	<-done
	if stats.busy.Load() != 0 || stats.rejected.Load() != 1 || stats.requests.Load() != 2 {
		t.Fatal("incorrect admission counters")
	}
	if w.Code != 503 || w.Header().Get("Retry-After") != "1" {
		t.Fatal(w.Code)
	}
}
