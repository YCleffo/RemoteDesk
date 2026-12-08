package identity

import "testing"

func TestDeviceName(t *testing.T) {
	for _, v := range []string{"PC", "Work laptop", "Компьютер"} {
		if !validDeviceName(v) {
			t.Error("valid name rejected")
		}
	}
	for _, v := range []string{"", " ", "PC\nName", "PC\u0000", "PC\u202e", " PC", "PC "} {
		if validDeviceName(v) {
			t.Error("invalid name accepted")
		}
	}
}
