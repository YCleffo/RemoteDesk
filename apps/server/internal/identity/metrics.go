package identity

import (
	"fmt"
	"io"
	"time"
)

// Only aggregate counts. Never emit user, device, session or ICE labels.
func (a *API) WriteMetrics(w io.Writer) {
	s := &a.signals
	var online, active, pending int
	s.mu.Lock()
	now := time.Now()
	for _, p := range s.presence {
		if p.until.After(now) {
			online++
		}
	}
	for _, v := range s.items {
		if d := v.desktop; d != nil && v.Expires.After(now) && !d.expired(now) {
			if d.connected {
				active++
			} else {
				pending++
			}
		}
	}
	s.mu.Unlock()
	fmt.Fprintf(w, "remotedesk_desktops_active %d\nremotedesk_desktops_pending %d\nremotedesk_desktops_limit %d\nremotedesk_hosts_online %d\n", active, pending, maxDesktops, online)
	fmt.Fprintf(w, "remotedesk_auth_busy %d\nremotedesk_auth_limit %d\nremotedesk_auth_rejected_total %d\n", len(a.passwordSlots), cap(a.passwordSlots), a.loginRejected.Load())
	fmt.Fprintf(w, "remotedesk_relay_pressure %d\n", a.relayPressure.Load())
	if a.relayMeasured.Load() {
		fmt.Fprintf(w, "remotedesk_relay_link_percent %d\n", a.relayUtilization.Load())
	}
	if a.db != nil {
		p := a.db.Stat()
		fmt.Fprintf(w, "remotedesk_db_busy %d\nremotedesk_db_connections %d\nremotedesk_db_limit %d\nremotedesk_db_empty_acquires_total %d\nremotedesk_db_acquire_seconds_total %g\n", p.AcquiredConns(), p.TotalConns(), p.MaxConns(), p.EmptyAcquireCount(), p.AcquireDuration().Seconds())
	}
}
