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

const latest = 4

// Production startup never runs DDL. Check the current role and schema before serving.
func CheckRuntime(ctx context.Context, db *pgxpool.Pool) error {
	var ok bool
	err := db.QueryRow(ctx, `SELECT current_user='remotedesk_app' AND session_user=current_user
        AND NOT (rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)
        AND NOT has_schema_privilege(current_user,'public','CREATE')
        AND NOT has_database_privilege(current_user,current_database(),'CREATE')
        AND NOT pg_has_role(current_user,'remotedesk_owner','MEMBER')
        AND NOT has_table_privilege(current_user,'schema_migrations','INSERT,UPDATE,DELETE,TRUNCATE')
        AND NOT has_table_privilege(current_user,'accounts','INSERT,DELETE,TRUNCATE')
        AND NOT has_column_privilege(current_user,'accounts','password_hash','UPDATE')
        AND NOT has_column_privilege(current_user,'accounts','email','UPDATE')
        AND has_column_privilege(current_user,'accounts','created_at','UPDATE')
        AND NOT EXISTS (
            SELECT FROM (VALUES ('auth_sessions'), ('enrollments'), ('devices'), ('connection_grants')) t(name)
            WHERE NOT has_table_privilege(current_user,t.name,'SELECT')
               OR NOT has_table_privilege(current_user,t.name,'INSERT')
               OR NOT has_table_privilege(current_user,t.name,'UPDATE')
               OR has_table_privilege(current_user,t.name,'TRUNCATE')
        )
        AND has_table_privilege(current_user,'devices','DELETE')
        AND has_table_privilege(current_user,'connection_grants','DELETE')
        AND (SELECT count(*)=$1::int AND min(version)=1 AND max(version)=$1::int FROM schema_migrations)
        FROM pg_roles WHERE rolname=current_user`, latest).Scan(&ok)
	if err != nil || !ok {
		return fmt.Errorf("runtime role or schema unavailable")
	}
	return nil
}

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
