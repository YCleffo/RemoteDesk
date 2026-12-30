//go:build !linux

package api

import "io"

// Production uses Linux. Runtime metrics remain available on other systems.
func processMetrics(io.Writer) {}
