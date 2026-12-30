// Package config validates the selected deployment boundary before opening sockets.
package config

import (
	"errors"
	"net"
	"net/url"
	"strconv"
	"strings"
)

type Config struct {
	Production    bool
	Addr          string
	Origins       []string
	SecureCookies bool
}

const defaultOrigins = "http://localhost:5173,http://127.0.0.1:5173,http://localhost:8080,http://127.0.0.1:8080"

func loopback(host string) bool {
	if strings.EqualFold(host, "localhost") {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}
func validPort(port string) bool {
	p, err := strconv.ParseUint(port, 10, 16)
	return err == nil && p > 0
}

// Require canonical ASCII DNS names. Browser origins omit the default :443.
func dnsName(host string) bool {
	if len(host) > 253 || !strings.Contains(host, ".") || net.ParseIP(host) != nil {
		return false
	}
	for _, label := range strings.Split(host, ".") {
		if len(label) < 1 || len(label) > 63 || label[0] == '-' || label[len(label)-1] == '-' {
			return false
		}
		for _, c := range label {
			if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
				return false
			}
		}
	}
	return host[strings.LastIndexByte(host, '.')+1] >= 'a'
}

// LocalHost validates the HTTP Host (not a forwarded header).
// Loopback hostnames and IP literals are the only supported development origins.
func LocalHost(authority string) bool {
	if loopback(authority) && !strings.Contains(authority, ":") {
		return true
	}
	if strings.HasPrefix(authority, "[") && strings.HasSuffix(authority, "]") {
		return loopback(strings.TrimSuffix(strings.TrimPrefix(authority, "["), "]"))
	}
	host, port, err := net.SplitHostPort(authority)
	return err == nil && loopback(host) && validPort(port)
}
func Load(getenv func(string) string) (Config, error) {
	var c Config
	if mode := getenv("REMOTEDESK_MODE"); mode != "" {
		if mode != "production" || getenv("REMOTEDESK_DEV_MODE") != "" || getenv("REMOTEDESK_CONTAINER_DEV") != "" ||
			getenv("REMOTEDESK_LISTEN") != "" || getenv("REMOTEDESK_ORIGINS") != "" {
			return c, errors.New("invalid or mixed deployment modes")
		}
		origin := getenv("REMOTEDESK_HTTPS_ORIGIN")
		host, ok := strings.CutPrefix(origin, "https://")
		if !ok || !dnsName(host) || host == "localhost" || strings.HasSuffix(host, ".localhost") {
			return c, errors.New("one canonical HTTPS DNS origin required")
		}
		return Config{Production: true, Addr: "127.0.0.1:8080", SecureCookies: true, Origins: []string{origin}}, nil
	}
	if getenv("REMOTEDESK_DEV_MODE") != "1" {
		return c, errors.New("explicit deployment mode required")
	}
	container := getenv("REMOTEDESK_CONTAINER_DEV")
	if container != "" && container != "1" {
		return c, errors.New("invalid container development flag")
	}
	c.Addr = getenv("REMOTEDESK_LISTEN")
	if c.Addr == "" {
		c.Addr = "127.0.0.1:8080"
	}
	host, port, err := net.SplitHostPort(c.Addr)
	if err != nil || !validPort(port) {
		return c, errors.New("invalid listen address")
	}
	// Docker's internal listener is intentionally wildcard. Compose must publish
	// it only on loopback; the explicit flag is not proof of container isolation.
	if !loopback(host) && !(container == "1" && c.Addr == ":8080") {
		return c, errors.New("non-loopback listen address denied")
	}
	raw := getenv("REMOTEDESK_ORIGINS")
	if origin := getenv("REMOTEDESK_HTTPS_ORIGIN"); origin != "" {
		u, err := url.Parse(origin)
		if container != "1" || raw != "" || len(origin) > 240 || err != nil || u.Scheme != "https" || u.User != nil || u.Hostname() == "" || origin != "https://"+u.Host ||
			strings.ContainsAny(u.Host, `"'\$ {}*;`) || strings.HasSuffix(u.Host, ":") || (u.Port() != "" && !validPort(u.Port())) {
			return c, errors.New("invalid HTTPS development reverse-proxy origin")
		}
		c.Origins = []string{origin}
		c.SecureCookies = true
		return c, nil
	}
	if raw == "" {
		raw = defaultOrigins
	}
	if len(raw) > 2048 {
		return c, errors.New("origin configuration too large")
	}
	for _, origin := range strings.Split(raw, ",") {
		u, err := url.Parse(origin)
		if err != nil || u.Scheme != "http" || u.User != nil || u.Path != "" || u.RawQuery != "" || u.ForceQuery || u.Fragment != "" || u.Opaque != "" || !LocalHost(u.Host) || origin != "http://"+u.Host {
			return c, errors.New("invalid local development origin")
		}
		c.Origins = append(c.Origins, origin)
	}
	return c, nil
}
