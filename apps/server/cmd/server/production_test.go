package main

import (
	"crypto/tls"
	"encoding/pem"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestProductionDatabase(t *testing.T) {
	dir := t.TempDir()
	ca := httptest.NewTLSServer(nil)
	defer ca.Close()
	root := filepath.Join(dir, "ca.pem")
	if err := os.WriteFile(root, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: ca.Certificate().Raw}), 0600); err != nil {
		t.Fatal(err)
	}
	for key, value := range map[string]string{"PGHOST": "pg.example.org", "PGPORT": "5432", "PGDATABASE": "remotedesk", "PGUSER": "remotedesk_app", "PGSSLMODE": "verify-full", "PGSSLROOTCERT": root, "CREDENTIALS_DIRECTORY": dir, "PGPASSWORD": "", "PGPASSFILE": "", "PGOPTIONS": "", "PGSERVICE": "", "PGSERVICEFILE": "", "PGSSLCERT": "", "PGSSLKEY": "", "PGSSLPASSWORD": ""} {
		t.Setenv(key, value)
	}
	if _, err := databaseConfig(true, "serve"); err == nil {
		t.Fatal("missing file accepted")
	}
	if err := os.WriteFile(filepath.Join(dir, "db-password"), []byte(strings.Repeat("x", 32)+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	pool, err := databaseConfig(true, "serve")
	if err != nil {
		t.Fatal(err)
	}
	c := pool.ConnConfig
	if c.TLSConfig.MinVersion < tls.VersionTLS12 || c.TLSConfig.InsecureSkipVerify || c.TLSConfig.ServerName != "pg.example.org" || len(c.Password) != 32 {
		t.Fatal("unexpected TLS or password settings")
	}
	for key, value := range map[string]string{"PGHOST": "pg.example.org,other.example.org", "PGUSER": "remotedesk_owner", "PGSSLMODE": "require", "PGSSLROOTCERT": "", "PGPASSWORD": "disallowed", "PGSERVICE": "default", "PGOPTIONS": "-c role=owner"} {
		t.Run(key, func(t *testing.T) {
			t.Setenv(key, value)
			if _, err := databaseConfig(true, "serve"); err == nil {
				t.Fatal("invalid production configuration accepted")
			}
		})
	}
	if _, err := databaseConfig(true, "migrate"); err == nil {
		t.Fatal("runtime migrator")
	}
	t.Setenv("PGUSER", "remotedesk_owner")
	if _, err := databaseConfig(true, "migrate"); err != nil {
		t.Fatal(err)
	}
}

func TestProductionICE(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("CREDENTIALS_DIRECTORY", dir)
	t.Setenv("REMOTEDESK_TURN_SECRET", "")
	t.Setenv("REMOTEDESK_STUN_URLS", "")
	t.Setenv("REMOTEDESK_TURN_URLS", "turn:relay.example.org:3478?transport=udp")
	if _, err := desktopICE(true); err == nil {
		t.Fatal("missing secret")
	}
	for _, value := range []string{"short", strings.Repeat("z", 32) + "\nnext", strings.Repeat("x", 1025), strings.Repeat("a", 64)} {
		if err := os.WriteFile(filepath.Join(dir, "turn-secret"), []byte(value), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := desktopICE(true); (err == nil) != (len(value) == 64) {
			t.Fatal("secret validation")
		}
	}
	t.Setenv("REMOTEDESK_TURN_URLS", "turns:relay.example.org:5349?transport=tcp")
	if _, err := desktopICE(true); err == nil {
		t.Fatal("relay unavailable to agent")
	}
}
