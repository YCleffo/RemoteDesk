package api

import (
	"net/http/httptest"
	"strings"
	"testing"

	"remotedesk.local/server/internal/identity"
)

func TestPrivateMetrics(t *testing.T) {
	h := New(&identity.API{}, nil)
	for _, tc := range []struct {
		addr, proxy string
		want        int
	}{
		{"127.0.0.1:1234", "", 200}, {"[::1]:1234", "", 200}, {"192.0.2.1:1234", "", 404}, {"127.0.0.1:1234", "192.0.2.1", 404},
	} {
		r := httptest.NewRequest("GET", "http://localhost/metrics", nil)
		r.RemoteAddr = tc.addr
		r.Header.Set("X-Forwarded-For", tc.proxy)
		w := httptest.NewRecorder()
		h.ServeHTTP(w, r)
		if w.Code != tc.want {
			t.Fatal(w.Code)
		}
		for _, name := range []string{"remotedesk_http_requests_total", "remotedesk_go_memory_bytes", "remotedesk_desktops_active"} {
			if strings.Contains(w.Body.String(), name) != (tc.want == 200) {
				t.Fatal(name)
			}
		}
	}
}
