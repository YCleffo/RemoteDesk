package main

import (
	"context"
	"errors"
	"net"
	"net/http"
	"time"
)

// healthcheck is a loopback-only readiness probe for the scratch image.
// It does not start the server, access credentials or follow redirects.
func healthcheck(addr string) error {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return errors.New("invalid healthcheck address")
	}
	if host == "" {
		host = "127.0.0.1"
	}
	transport := &http.Transport{Proxy: nil}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport, Timeout: 3 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "http://"+net.JoinHostPort(host, port)+"/readyz", nil)
	if err != nil {
		return errors.New("invalid readiness request")
	}
	res, err := client.Do(req)
	if err != nil {
		return errors.New("readiness request failed")
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		return errors.New("service not ready")
	}
	return nil
}
