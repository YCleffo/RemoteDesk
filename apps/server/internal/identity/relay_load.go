package identity

import (
	"context"
	"errors"
	"os"
	"regexp"
	"strconv"
	"strings"
	"time"
)

type linkSample struct {
	at     time.Time
	rx, tx uint64
}

// Compose mounts only the selected host interface's counters read-only.
func linkDirectory(name string) (string, error) {
	iface, host := strings.CutPrefix(name, "host:")
	if !regexp.MustCompile("^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,14}$").MatchString(iface) {
		return "", errors.New("invalid relay interface")
	}
	if host {
		return "/run/relay/" + iface, nil
	}
	return "/sys/class/net/" + iface + "/statistics", nil
}

func readLink(dir string) (linkSample, error) {
	s := linkSample{at: time.Now()}
	for _, field := range []struct {
		name string
		dst  *uint64
	}{{"rx_bytes", &s.rx}, {"tx_bytes", &s.tx}} {
		b, err := os.ReadFile(dir + "/" + field.name)
		if err != nil {
			return linkSample{}, err
		}
		*field.dst, err = strconv.ParseUint(strings.TrimSpace(string(b)), 10, 64)
		if err != nil {
			return linkSample{}, err
		}
	}
	return s, nil
}

type relayMeter struct {
	previous                       linkSample
	level                          uint32
	high, critical, belowHigh, low int
}

// Full-duplex link. A relayed packet contributes to both directions.
func (m *relayMeter) observe(s linkSample, mbps uint64) (uint32, uint32, bool) {
	p := m.previous
	elapsed := s.at.Sub(p.at)
	if s.at.IsZero() || p.at.IsZero() || elapsed <= 0 || elapsed > 6*time.Second || s.rx < p.rx || s.tx < p.tx {
		*m = relayMeter{previous: s}
		return 0, 0, false
	}
	m.previous = s
	use := uint32(min(100.0, float64(max(s.rx-p.rx, s.tx-p.tx))*800/elapsed.Seconds()/float64(mbps)/1e6))
	// Track overlapping thresholds independently. Alternating 91/93% still
	// counts as sustained high load even if it never stays critical.
	streak := func(n int, yes bool) int {
		if yes {
			return min(n+1, 5)
		}
		return 0
	}
	m.high = streak(m.high, use >= 80)
	m.critical = streak(m.critical, use >= 92)
	m.belowHigh = streak(m.belowHigh, use < 80)
	m.low = streak(m.low, use < 65)
	switch {
	case m.critical >= 3:
		m.level = 2
	case m.high >= 3:
		m.level = max(1, m.level)
	case m.low >= 5:
		m.level = 0
	case m.belowHigh >= 5:
		m.level = min(1, m.level)
	}
	return use, m.level, true
}

// Only enable this when the API observes the single relay's uplink.
func (a *API) MonitorRelay(ctx context.Context, name, capacity string) error {
	if name == "" && capacity == "" {
		return nil
	}
	mbps, err := strconv.ParseUint(capacity, 10, 32)
	if err != nil || mbps == 0 || mbps > 1000000 || len(a.desktopICE.turn) != 1 {
		return errors.New("invalid relay monitor configuration")
	}
	dir, err := linkDirectory(name)
	if err != nil {
		return err
	}
	initial, err := readLink(dir)
	if err != nil {
		return err
	}
	go func() {
		ticker := time.NewTicker(2 * time.Second)
		defer ticker.Stop()
		meter := relayMeter{previous: initial}
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				sample, _ := readLink(dir) // A missing sample clears stale pressure.
				pct, level, valid := meter.observe(sample, mbps)
				a.relayPressure.Store(level)
				a.relayUtilization.Store(pct)
				a.relayMeasured.Store(valid)
			}
		}
	}()
	return nil
}
