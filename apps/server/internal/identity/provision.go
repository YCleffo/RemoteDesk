package identity

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"unicode/utf8"

	"github.com/jackc/pgx/v5/pgxpool"
	"golang.org/x/crypto/bcrypt"
)

// Provision is restricted to the offline owner command. It never issues a login session.
func Provision(ctx context.Context, db *pgxpool.Pool, input io.Reader) error {
	raw, err := io.ReadAll(io.LimitReader(input, 4097))
	var c credentials
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.DisallowUnknownFields()
	if err != nil || len(raw) > 4096 || !utf8.Valid(raw) || decoder.Decode(&c) != nil || decoder.Decode(new(any)) != io.EOF {
		return errors.New("invalid account data")
	}
	email, ok := normalizeEmail(c.Email)
	if !ok || !validPassword(c.Password) {
		return errors.New("invalid account data")
	}
	hash, err := bcrypt.GenerateFromPassword([]byte(c.Password), 12)
	if err != nil {
		return err
	}
	_, err = db.Exec(ctx, "INSERT INTO accounts(email,password_hash) VALUES($1,$2)", email, string(hash))
	return err
}
