package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestHealthcheck(t *testing.T) {
	for _, code := range []int{200, 302, 503} {
		s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.URL.Path != "/readyz" {
				t.Error("wrong readiness path")
			}
			if code == 302 {
				w.Header().Set("Location", "/readyz")
			}
			w.WriteHeader(code)
		}))
		err := healthcheck(strings.TrimPrefix(s.URL, "http://"))
		s.Close()
		if (err == nil) != (code == 200) {
			t.Fatalf("status %d: unexpected result %v", code, err)
		}
	}
}
