package main

import (
	"crypto/tls"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
	"remotedesk.local/server/internal/identity"
)

var errConfig = errors.New("invalid production settings")

// systemd credentials or a private directory supplied to the offline commands.
func credential(name string) (string, error) {
	dir := os.Getenv("CREDENTIALS_DIRECTORY")
	if !filepath.IsAbs(dir) {
		return "", errConfig
	}
	f, err := os.Open(filepath.Join(dir, name))
	if err != nil {
		return "", errConfig
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, 1025))
	value := strings.TrimSuffix(strings.TrimSuffix(string(b), "\n"), "\r")
	if err != nil || len(b) > 1024 || len(value) < 16 || strings.ContainsAny(value, "\x00\r\n") || strings.TrimSpace(value) != value {
		return "", errConfig
	}
	return value, nil
}

func databaseConfig(prod bool, action string) (*pgxpool.Config, error) {
	if prod {
		for _, key := range []string{"PGSERVICE", "PGSERVICEFILE", "PGOPTIONS", "PGPASSWORD", "PGPASSFILE", "PGSSLCERT", "PGSSLKEY", "PGSSLPASSWORD"} {
			if os.Getenv(key) != "" {
				return nil, errConfig
			}
		}
		if os.Getenv("PGSSLMODE") != "verify-full" || !filepath.IsAbs(os.Getenv("PGSSLROOTCERT")) || os.Getenv("PGHOST") == "" || os.Getenv("PGDATABASE") == "" {
			return nil, errConfig
		}
	}
	pool, err := pgxpool.ParseConfig("")
	if err != nil || !prod {
		return pool, err
	}
	c := pool.ConnConfig
	role := "remotedesk_app"
	if action != "serve" {
		role = "remotedesk_owner"
	}
	if c.User != role || len(c.Fallbacks) != 0 || c.TLSConfig == nil || c.TLSConfig.InsecureSkipVerify ||
		c.TLSConfig.RootCAs == nil || c.TLSConfig.ServerName != os.Getenv("PGHOST") || c.Host != os.Getenv("PGHOST") {
		return nil, errConfig
	}
	password, err := credential("db-password")
	if err != nil {
		return nil, err
	}
	c.Password = password
	c.TLSConfig.MinVersion = tls.VersionTLS12
	c.ConnectTimeout = 5 * time.Second
	c.RuntimeParams["search_path"] = "public, pg_temp"
	c.RuntimeParams["statement_timeout"] = "15000"
	c.RuntimeParams["idle_in_transaction_session_timeout"] = "15000"
	return pool, nil
}

func desktopICE(prod bool) (identity.DesktopICE, error) {
	stun, turn, secret := os.Getenv("REMOTEDESK_STUN_URLS"), os.Getenv("REMOTEDESK_TURN_URLS"), os.Getenv("REMOTEDESK_TURN_SECRET")
	if prod {
		if secret != "" {
			return identity.DesktopICE{}, errConfig
		}
		var err error
		secret, err = credential("turn-secret")
		if err != nil {
			return identity.DesktopICE{}, err
		}
	}
	ice, err := identity.ParseDesktopICE(stun, turn, secret)
	if err == nil && prod && !ice.SupportsAgentRelay() {
		return identity.DesktopICE{}, errConfig
	}
	return ice, err
}
