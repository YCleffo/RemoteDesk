package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
	"remotedesk.local/server/internal/api"
	"remotedesk.local/server/internal/config"
	"remotedesk.local/server/internal/identity"
)

func main() {
	cfg, err := config.Load(os.Getenv)
	if err != nil {
		slog.Error("configuration denied", "reason", err.Error())
		os.Exit(1)
	}
	addr := cfg.Addr
	action := "serve"
	if len(os.Args) > 1 {
		if len(os.Args) == 2 && os.Args[1] == "healthcheck" {
			if err := healthcheck(addr); err != nil {
				slog.Error("service not ready")
				os.Exit(1)
			}
			return
		}
		if !cfg.Production || len(os.Args) != 2 || (os.Args[1] != "migrate" && os.Args[1] != "create-account") {
			slog.Error("unknown server argument")
			os.Exit(1)
		}
		action = os.Args[1]
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	startup, cancelStartup := context.WithTimeout(ctx, 30*time.Second)
	dbConfig, err := databaseConfig(cfg.Production, action)
	if err != nil {
		slog.Error("database configuration failed")
		os.Exit(1)
	}
	dbConfig.MaxConns = 16
	dbConfig.MinConns = 0
	db, err := pgxpool.NewWithConfig(startup, dbConfig)
	if err != nil {
		slog.Error("database configuration failed")
		os.Exit(1)
	}
	defer db.Close()
	if err = db.Ping(startup); err != nil {
		slog.Error("database unavailable")
		os.Exit(1)
	}
	switch {
	case action == "create-account":
		// A stalled credentials pipe must not keep the owner command alive.
		stopRead := context.AfterFunc(startup, func() { _ = os.Stdin.Close() })
		err = identity.Provision(startup, db, os.Stdin)
		stopRead()
	case cfg.Production && action == "serve":
		err = identity.CheckRuntime(startup, db)
	default:
		err = identity.Migrate(startup, db)
	}
	cancelStartup()
	if err != nil {
		slog.Error("database startup operation failed", "operation", action)
		os.Exit(1)
	}
	if action != "serve" {
		return
	}
	ice, err := desktopICE(cfg.Production)
	if err != nil {
		slog.Error("desktop ICE configuration denied", "reason", err.Error())
		os.Exit(1)
	}
	ident := identity.New(db, cfg.SecureCookies, cfg.Origins, !cfg.Production)
	ident.ConfigureDesktopICE(ice)
	if err := ident.MonitorRelay(ctx, os.Getenv("REMOTEDESK_RELAY_INTERFACE"), os.Getenv("REMOTEDESK_RELAY_MBPS")); err != nil {
		slog.Error("cannot initialize relay monitor")
		os.Exit(1)
	}
	srv := &http.Server{
		Addr: addr, Handler: api.New(ident, db.Ping),
		ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 10 * time.Second,
		WriteTimeout: 15 * time.Second, IdleTimeout: 60 * time.Second, MaxHeaderBytes: 16 << 10,
	}
	errs := make(chan error, 1)
	go func() { errs <- srv.ListenAndServe() }()
	slog.Info("starting identity API", "addr", addr)
	select {
	case err := <-errs:
		if !errors.Is(err, http.ErrServerClosed) {
			slog.Error("server failed", "operation", "http")
			os.Exit(1)
		}
	case <-ctx.Done():
		shutdown, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if err := srv.Shutdown(shutdown); err != nil {
			slog.Error("shutdown failed", "operation", "http")
			os.Exit(1)
		}
	}
}
