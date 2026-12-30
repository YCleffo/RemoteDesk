package api

import (
	"fmt"
	"io"
	"syscall"
)

func processMetrics(w io.Writer) {
	var usage syscall.Rusage
	if syscall.Getrusage(syscall.RUSAGE_SELF, &usage) == nil {
		seconds := float64(usage.Utime.Nano()+usage.Stime.Nano()) / 1e9
		fmt.Fprintf(w, "remotedesk_process_cpu_seconds_total %g\nremotedesk_process_peak_rss_bytes %d\n", seconds, usage.Maxrss*1024)
	}
}
