package identity

import (
	"context"
	"github.com/jackc/pgx/v5"
	"time"
)

// Rollback uses a separate bounded context even after a request is cancelled.
func rollback(tx pgx.Tx) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	_ = tx.Rollback(ctx)
}
