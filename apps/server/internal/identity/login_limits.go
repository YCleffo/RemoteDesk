package identity

import (
	"crypto/sha256"
	"sync"
	"time"

	"golang.org/x/time/rate"
)

// Share a budget across login and registration, regardless of whether the
// account exists. The proxy separately limits requests per client address.
type loginLimits struct {
	mu      sync.Mutex
	entries map[[32]byte]*loginBudget
	sweep   time.Time
}
type loginBudget struct {
	bucket *rate.Limiter
	last   time.Time
}

func (l *loginLimits) allow(email string, now time.Time, global *rate.Limiter) bool {
	key := sha256.Sum256([]byte(email))
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.entries == nil {
		l.entries = make(map[[32]byte]*loginBudget)
	}
	if !now.Before(l.sweep) {
		for id, b := range l.entries {
			if now.Sub(b.last) >= time.Minute {
				delete(l.entries, id)
			}
		}
		l.sweep = now.Add(10 * time.Second)
	}
	b := l.entries[key]
	if b != nil && b.bucket.TokensAt(now) < 1 {
		return false
	}
	if !global.AllowN(now, 1) {
		return false
	}
	if b == nil {
		if len(l.entries) >= 8192 {
			return false
		}
		b = &loginBudget{bucket: rate.NewLimiter(rate.Every(5*time.Second), 5)}
		l.entries[key] = b
	}
	b.last = now
	return b.bucket.AllowN(now, 1)
}
