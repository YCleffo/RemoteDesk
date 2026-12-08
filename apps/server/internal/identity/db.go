package identity

import (
	"context"
	"embed"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
)

//go:embed migrations/*.sql
var migrations embed.FS

func Migrate(ctx context.Context, db *pgxpool.Pool) error {
	tx, err := db.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() {
		cleanup, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		_ = tx.Rollback(cleanup)
	}()
	if _, err = tx.Exec(ctx, "SELECT pg_advisory_xact_lock(527001)"); err != nil {
		return err
	}
	if _, err = tx.Exec(ctx, "CREATE TABLE IF NOT EXISTS schema_migrations (version integer PRIMARY KEY, applied_at timestamptz NOT NULL DEFAULT now())"); err != nil {
		return err
	}
	var version, count, invalid int
	if err = tx.QueryRow(ctx, "SELECT COALESCE(max(version),0), count(*), count(*) FILTER (WHERE version <= 0) FROM schema_migrations").Scan(&version, &count, &invalid); err != nil {
		return err
	}
	const latest = 3
	if invalid != 0 || version < 0 || count != version || version > latest {
		return fmt.Errorf("unsupported or noncontiguous schema version %d", version)
	}
	for next := version + 1; next <= latest; next++ {
		sql, err := migrations.ReadFile(fmt.Sprintf("migrations/%03d.sql", next))
		if err != nil {
			return err
		}
		if _, err = tx.Exec(ctx, string(sql)); err != nil {
			return err
		}
		if _, err = tx.Exec(ctx, "INSERT INTO schema_migrations(version) VALUES($1)", next); err != nil {
			return err
		}
	}
	return tx.Commit(ctx)
}
