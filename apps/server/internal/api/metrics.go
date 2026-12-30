package api

import (
	"fmt"
	"net"
	"net/http"
	"runtime/metrics"
	"sync/atomic"

	"remotedesk.local/server/internal/identity"
)

type traffic struct {
	requests, rejected atomic.Uint64
	busy               atomic.Int64
}

func (m *traffic) metrics(ident *identity.API) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		host, _, err := net.SplitHostPort(r.RemoteAddr)
		if err != nil || !net.ParseIP(host).IsLoopback() || r.Header.Get("Forwarded") != "" || r.Header.Get("X-Forwarded-For") != "" || r.Header.Get("X-Real-IP") != "" {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
		fmt.Fprintf(w, "remotedesk_http_requests_total %d\nremotedesk_http_in_flight %d\nremotedesk_http_overload_total %d\n", m.requests.Load(), m.busy.Load(), m.rejected.Load())
		processMetrics(w)
		samples := []metrics.Sample{
			{Name: "/memory/classes/heap/objects:bytes"},
			{Name: "/memory/classes/total:bytes"},
			{Name: "/memory/classes/heap/released:bytes"},
			{Name: "/sched/goroutines:goroutines"},
			{Name: "/gc/cycles/total:gc-cycles"},
		}
		metrics.Read(samples)
		fmt.Fprintf(w, "remotedesk_go_heap_bytes %d\nremotedesk_go_memory_bytes %d\nremotedesk_go_goroutines %d\nremotedesk_go_gc_cycles_total %d\n", samples[0].Value.Uint64(), samples[1].Value.Uint64()-samples[2].Value.Uint64(), samples[3].Value.Uint64(), samples[4].Value.Uint64())
		if ident != nil {
			ident.WriteMetrics(w)
		}
	}
}
