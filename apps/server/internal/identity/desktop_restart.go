package identity

import (
	"crypto/sha256"
	"strings"
	"time"
)

const maxICERestarts = 3
const restartTimeout = 12 * time.Second

type desktopRestart struct {
	enabled      bool
	generation   uint8
	until        time.Time
	viewer, host iceIdentity
}

// Keep only digests once the signaling window closes. All sections use the
// same bundled transport. Conflicting attributes disable in-place restart.
type iceIdentity struct {
	fingerprint, fragment, password [32]byte
}

func transportIdentity(raw string) iceIdentity {
	var id iceIdentity
	for line := range strings.Lines(raw) {
		key, value, ok := strings.Cut(strings.TrimSpace(line), ":")
		if !ok {
			continue
		}
		var dst *[32]byte
		switch key {
		case "a=fingerprint":
			dst = &id.fingerprint
		case "a=ice-ufrag":
			dst = &id.fragment
		case "a=ice-pwd":
			dst = &id.password
		default:
			continue
		}
		hash := sha256.Sum256([]byte(value))
		if value == "" || (*dst != [32]byte{} && *dst != hash) {
			return iceIdentity{}
		}
		*dst = hash
	}
	return id
}

func (id iceIdentity) valid() bool {
	return id.fingerprint != [32]byte{} && id.fragment != [32]byte{} && id.password != [32]byte{}
}

func (id iceIdentity) replaces(old iceIdentity) bool {
	return id.valid() && id.fingerprint == old.fingerprint && id.fragment != old.fragment && id.password != old.password
}

// Called under the signal store lock, after the normal participant and
// permission checks. A restart never re-enters discovery or grants consent.
func (v *exchange) applyRestart(agent bool, u *desktopUpdate, now time.Time) bool {
	d := v.desktop
	r := &d.restart
	if u.RestartSDP == "" {
		if agent && !r.until.IsZero() && v.Answer == "" {
			// An in-flight host poll learns of the new offer. Its old link
			// state and candidates must not cross into the new generation.
			if u.ICEGeneration != r.generation-1 || u.Answer != "" {
				return false
			}
			u.Connected, u.Candidates = false, nil
			return true
		}
		return u.ICEGeneration == r.generation
	}
	if !r.enabled || !d.established || u.ICEGeneration > maxICERestarts {
		return false
	}
	if u.ICEGeneration == r.generation && (!agent || v.Answer != "") {
		// Identical retry after a lost response. Never reset the deadline.
		return (agent && v.Answer == u.RestartSDP) || (!agent && v.Offer == u.RestartSDP)
	}
	if !validDesktopSDP(u.RestartSDP, d.scope, agent, d.rights.Audio) {
		return false
	}
	next := transportIdentity(u.RestartSDP)
	if agent {
		if u.ICEGeneration != r.generation || r.until.IsZero() || v.Answer != "" || !next.replaces(r.host) {
			return false
		}
		r.host, v.Answer = next, u.RestartSDP
		return true
	}
	if u.ICEGeneration != r.generation+1 || !next.replaces(r.viewer) {
		return false
	}
	if r.until.IsZero() {
		r.until = now.Add(restartTimeout)
	} else if d.directOnly || v.Answer == "" || now.Before(r.until.Add(-restartTimeout+3*time.Second)) {
		// A stalled, answered negotiation may retry via relay. The original
		// recovery deadline and both participant leases still apply.
		return false
	}
	r.viewer, r.generation = next, u.ICEGeneration
	d.negotiateBy = r.until
	d.connected, d.local, d.remote = false, nil, nil
	v.Offer, v.Answer = u.RestartSDP, ""
	return true
}
