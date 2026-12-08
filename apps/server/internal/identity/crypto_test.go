package identity

import (
	"bytes"
	"testing"
)

func TestToken(t *testing.T) {
	a, hash, err := newToken()
	if err != nil || !validToken(a) || len(hash) != 32 || !bytes.Equal(hash, digest(a)) {
		t.Fatal("invalid token")
	}
	b, _, err := newToken()
	if err != nil || a == b || validToken("short") || validToken(a+"=") {
		t.Fatal("invalid token validation")
	}
}
func TestCredentials(t *testing.T) {
	if e, ok := normalizeEmail(" Owner@Example.COM "); !ok || e != "owner@example.com" {
		t.Fatal("invalid normalization")
	}
	if _, ok := normalizeEmail("Name <a@example.com>"); ok {
		t.Fatal("display name accepted")
	}
	if validPassword("short") || !validPassword("long-example-passphrase") {
		t.Fatal("invalid password policy")
	}
}
