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
	if len(os.Args) > 1 {
		if len(os.Args) == 2 && os.Args[1] == "healthcheck" {
			if err := healthcheck(addr); err != nil {
				slog.Error("service not ready")
				os.Exit(1)
			}
			return
		}
		slog.Error("unknown server argument")
		os.Exit(1)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	startup, cancelStartup := context.WithTimeout(ctx, 30*time.Second)
	dbConfig, err := pgxpool.ParseConfig("")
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
	if err = identity.Migrate(startup, db); err != nil {
		slog.Error("database migration failed")
		os.Exit(1)
	}
	cancelStartup()
	ice, err := identity.ParseDesktopICE(os.Getenv("REMOTEDESK_STUN_URLS"), os.Getenv("REMOTEDESK_TURN_URLS"), os.Getenv("REMOTEDESK_TURN_SECRET"))
	if err != nil {
		slog.Error("desktop ICE configuration denied", "reason", err.Error())
		os.Exit(1)
	}
	ident := identity.New(db, cfg.SecureCookies, cfg.Origins)
	ident.ConfigureDesktopICE(ice)
	srv := &http.Server{
		Addr: addr, Handler: api.New(ident, db.Ping),
		ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 10 * time.Second,
		WriteTimeout: 15 * time.Second, IdleTimeout: 60 * time.Second, MaxHeaderBytes: 16 << 10,
	}
	errs := make(chan error, 1)
	go func() { errs <- srv.ListenAndServe() }()
	slog.Info("starting local identity API", "addr", addr)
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
