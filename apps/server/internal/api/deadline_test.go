package api

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestRequestContextBounded(t *testing.T) {
	h := new(traffic).guard(1)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		deadline, ok := r.Context().Deadline()
		if !ok || time.Until(deadline) > requestDeadline || time.Until(deadline) <= 0 {
			t.Error("missing bounded handler deadline")
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	w := httptest.NewRecorder()
	h.ServeHTTP(w, request("GET", "/"))
	if w.Code != http.StatusNoContent {
		t.Fatal(w.Code)
	}
}

func TestRequestRespectsEarlierDeadline(t *testing.T) {
	parent, cancel := context.WithTimeout(context.Background(), time.Second)
	defer cancel()
	expected, _ := parent.Deadline()
	h := new(traffic).guard(1)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		actual, ok := r.Context().Deadline()
		if !ok || actual.After(expected) {
			t.Error("parent deadline extended")
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	h.ServeHTTP(httptest.NewRecorder(), request("GET", "/").WithContext(parent))
}

func TestChunkedBodyBoundary(t *testing.T) {
	h := new(traffic).guard(1)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, err := io.ReadAll(r.Body)
		if err != nil {
			w.WriteHeader(http.StatusRequestEntityTooLarge)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	for _, n := range []int{8192, 8193} {
		r := httptest.NewRequest("POST", "http://localhost/test", strings.NewReader(strings.Repeat("x", n)))
		r.ContentLength = -1
		w := httptest.NewRecorder()
		h.ServeHTTP(w, r)
		expected := http.StatusNoContent
		if n > 8192 {
			expected = http.StatusRequestEntityTooLarge
		}
		if w.Code != expected {
			t.Fatalf("size %d: %d", n, w.Code)
		}
	}
}

func TestAdmissionRecoveryAfterCancellation(t *testing.T) {
	entered := make(chan struct{})
	done := make(chan struct{})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	h := new(traffic).guard(1)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/blocked" {
			close(entered)
			<-r.Context().Done()
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	go func() {
		defer close(done)
		h.ServeHTTP(httptest.NewRecorder(), request("GET", "/blocked").WithContext(ctx))
	}()
	select {
	case <-entered:
	case <-time.After(time.Second):
		t.Fatal("handler did not start")
	}
	w := httptest.NewRecorder()
	h.ServeHTTP(w, request("GET", "/"))
	if w.Code != http.StatusServiceUnavailable {
		t.Fatal(w.Code)
	}
	cancel()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("cancel did not release handler")
	}
	w = httptest.NewRecorder()
	h.ServeHTTP(w, request("GET", "/"))
	if w.Code != http.StatusNoContent {
		t.Fatal("admission slot not released", w.Code)
	}
}
