package config

import "testing"

func TestProduction(t *testing.T) {
	const origin = "https://desk.example.org"
	env := map[string]string{"REMOTEDESK_MODE": "production", "REMOTEDESK_HTTPS_ORIGIN": origin}
	read := func(key string) string { return env[key] }
	cfg, err := Load(read)
	if err != nil || !cfg.Production || cfg.Addr != "127.0.0.1:8080" || !cfg.SecureCookies || len(cfg.Origins) != 1 || cfg.Origins[0] != origin {
		t.Fatal("unexpected production boundary")
	}
	for _, key := range []string{"REMOTEDESK_DEV_MODE", "REMOTEDESK_CONTAINER_DEV", "REMOTEDESK_LISTEN", "REMOTEDESK_ORIGINS"} {
		env[key] = "1"
		if _, err = Load(read); err == nil {
			t.Error("mixed configuration", key)
		}
		delete(env, key)
	}
	for _, bad := range []string{"", "https://localhost", "https://127.0.0.1", "https://[::1]", "https://a.localhost", "https://a..org", "https://*.example.org", "https://-desk.example.org", origin + ":443", origin + "/", origin + "?x", origin + "#", "https://user@desk.example.org", "http://desk.example.org"} {
		env["REMOTEDESK_HTTPS_ORIGIN"] = bad
		if _, err = Load(read); err == nil {
			t.Error("accepted", bad)
		}
	}
}

func TestLoad(t *testing.T) {
	for _, tt := range []struct {
		name  string
		env   map[string]string
		valid bool
	}{
		{"default", map[string]string{"REMOTEDESK_DEV_MODE": "1"}, true},
		{"disabled", map[string]string{}, false},
		{"wildcard", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_LISTEN": "0.0.0.0:8080"}, false},
		{"container", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_CONTAINER_DEV": "1", "REMOTEDESK_LISTEN": ":8080"}, true},
		{"container wrong port", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_CONTAINER_DEV": "1", "REMOTEDESK_LISTEN": ":8081"}, false},
		{"ipv6", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_LISTEN": "[::1]:8080"}, true},
		{"bad port", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_LISTEN": "localhost:0"}, false},
		{"public origin", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_ORIGINS": "http://example.test"}, false},
		{"origin path", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_ORIGINS": "http://localhost:5173/a"}, false},
		{"origin user", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_ORIGINS": "http://user@localhost:5173"}, false},
		{"ipv6 origin", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_ORIGINS": "http://[::1]:5173"}, true},
		{"wildcard origin", map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_ORIGINS": "*"}, false},
	} {
		t.Run(tt.name, func(t *testing.T) {
			_, err := Load(func(k string) string { return tt.env[k] })
			if (err == nil) != tt.valid {
				t.Fatalf("unexpected validation result: %v", err)
			}
		})
	}
}
func TestLocalHost(t *testing.T) {
	for _, host := range []string{"localhost", "localhost:5173", "127.0.0.1:18780", "[::1]:8080", "[::1]"} {
		if !LocalHost(host) {
			t.Errorf("rejected %q", host)
		}
	}
	for _, host := range []string{"", "localhost.example.test", "example.test", "0.0.0.0:8080", "localhost:0", "localhost:99999", "localhost:abc", "localhost/path", "user@localhost"} {
		if LocalHost(host) {
			t.Errorf("accepted %q", host)
		}
	}
}

func TestHTTPSDevelopmentCookiesUseOnlyOneExplicitOrigin(t *testing.T) {
	env := map[string]string{"REMOTEDESK_DEV_MODE": "1", "REMOTEDESK_CONTAINER_DEV": "1", "REMOTEDESK_LISTEN": ":8080", "REMOTEDESK_HTTPS_ORIGIN": "https://lan.example.test:8443"}
	read := func(k string) string { return env[k] }
	cfg, err := Load(read)
	if err != nil || !cfg.SecureCookies || len(cfg.Origins) != 1 || cfg.Origins[0] != env["REMOTEDESK_HTTPS_ORIGIN"] {
		t.Fatalf("unexpected HTTPS config: %+v %v", cfg, err)
	}
	for _, bad := range []string{"http://lan.example.test", "https://lan.example.test/", "https://user@lan.example.test", "https://*.example.test", "https://lan.example.test:0"} {
		env["REMOTEDESK_HTTPS_ORIGIN"] = bad
		if _, err := Load(read); err == nil {
			t.Errorf("accepted %q", bad)
		}
	}
	env["REMOTEDESK_HTTPS_ORIGIN"] = "https://lan.example.test:8443"
	env["REMOTEDESK_ORIGINS"] = "http://localhost:5173"
	if _, err := Load(read); err == nil {
		t.Fatal("accepted mixed browser HTTP and HTTPS origins")
	}
}
