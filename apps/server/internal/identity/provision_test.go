package identity

import (
	"context"
	"strings"
	"testing"
)

func TestInvalidProvisioningDoesNotReachDatabase(t *testing.T) {
	for _, input := range []string{
		`{}`, `{"email":"invalid","password":"a long password"}`,
		`{"email":"a@example.org","password":"short"}`,
		`{"email":"a@example.org","password":"a long password","extra":1}`,
		`{"email":"a@example.org","password":"a long password"}{}`,
		`{"email":"a@example.org","password":"a long password"}` + strings.Repeat(" ", 4096),
	} {
		if err := Provision(context.Background(), nil, strings.NewReader(input)); err == nil || err.Error() != "invalid account data" {
			t.Fatal("invalid account input not rejected")
		}
	}
}
