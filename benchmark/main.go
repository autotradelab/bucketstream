package main

import (
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"os/signal"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"syscall"
	"time"
)

const (
	collectorURL = "http://bucketstream:8080/api/event"
	reportURL    = "http://bucketstream:8081/api/v1/sites/history-a.bench.test/"
	spoolPath    = "/var/lib/bucketstream/spool.sqlite"
)

type load struct {
	rich             bool
	site             string
	id               int
	workers          int
	duration         time.Duration
	events           int64
	eventsPerVisitor int64
}

type result struct {
	accepted    int64
	unavailable int64
	latencies   []time.Duration
	elapsed     time.Duration
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "benchmark failed:", err)
		os.Exit(1)
	}
}

func run() error {
	events := flag.Int64("events", 10_000_000, "events to archive for the report benchmark (0 skips it)")
	eventsPerVisitor := flag.Int64("events-per-visitor", 20, "events per synthetic visitor in the report fixture")
	lookback := flag.Int("lookback-days", 30, "number of UTC days in the historical reports")
	rich := flag.Bool("rich", false, "populate every breakdown dimension in the report fixture")
	seedOnly := flag.Bool("seed-only", false, "archive the report fixture and skip report requests")
	reportsOnly := flag.Bool("reports-only", false, "measure reports against a previously archived fixture")
	concurrency := flag.String("concurrency", "32,128,512", "comma-separated concurrent POST workers per ingest stage")
	duration := flag.Duration("duration", 30*time.Second, "time to start POSTs per ingest stage (0 skips the sweep)")
	seedWorkers := flag.Int("seed-workers", 128, "concurrent POST workers used to populate the archive")
	queries := flag.Int("queries", 10, "number of timed repeats per report endpoint")
	drainTimeout := flag.Duration("drain-timeout", 5*time.Minute, "maximum wait for the SQLite spool to drain after each phase")
	flag.Parse()

	if flag.NArg() != 0 || *events < 0 || *duration < 0 || (*events == 0 && *duration == 0) ||
		*eventsPerVisitor < 2 || *seedWorkers < 1 || *queries < 1 || *drainTimeout <= 0 ||
		*lookback < 1 || *lookback > 366 || (*seedOnly && *reportsOnly) ||
		((*seedOnly || *reportsOnly) && (*events == 0 || *duration != 0)) {
		return fmt.Errorf("invalid arguments, run with -help for options")
	}
	var workers []int
	for _, field := range strings.Split(*concurrency, ",") {
		n, err := strconv.Atoi(strings.TrimSpace(field))
		if err != nil || n < 1 {
			return fmt.Errorf("invalid concurrency %q", field)
		}
		workers = append(workers, n)
	}

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	transport := &http.Transport{
		MaxIdleConns:        max(slices.Max(workers), *seedWorkers),
		MaxIdleConnsPerHost: max(slices.Max(workers), *seedWorkers),
		IdleConnTimeout:     4 * time.Second,
	}
	defer transport.CloseIdleConnections()
	client := &http.Client{
		Transport: transport,
		Timeout:   2 * time.Minute,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
	measureFixture := func() error {
		to := time.Now().UTC().Truncate(24*time.Hour).AddDate(0, 0, 1)
		return measureReports(ctx, client, to, *lookback, *events, (*events-1) / *eventsPerVisitor + 1, *queries)
	}

	sequence, pending, err := spoolState(ctx)
	if err != nil {
		return err
	}
	if *reportsOnly {
		if pending != 0 {
			return fmt.Errorf("wait for the report fixture to finish archiving before measuring it")
		}
		return measureFixture()
	}
	if sequence != 0 {
		return fmt.Errorf("the benchmark needs fresh volumes, found %d previously accepted events", sequence)
	}

	fmt.Println("Warming the collector and archive with one event")
	if _, err := runLoad(ctx, client, load{site: "ingest", id: 1, workers: 1, events: 1}); err != nil {
		return err
	}
	sequence++
	if err := waitForArchive(ctx, *drainTimeout, sequence); err != nil {
		return err
	}

	if *duration > 0 {
		fmt.Printf("Ingest sweep (stage duration %s)\n", *duration)
		for i, count := range workers {
			r, err := runLoad(ctx, client, load{
				site: "ingest", id: i + 2, workers: count, duration: *duration,
			})
			if err != nil {
				return err
			}
			requests := r.accepted + r.unavailable
			fmt.Printf("  workers=%d elapsed=%.2fs requests/s=%.1f accepted/s=%.1f HTTP_202=%d HTTP_503=%d (%.2f%%) accepted_latency=%s\n",
				count, r.elapsed.Seconds(), float64(requests)/r.elapsed.Seconds(),
				float64(r.accepted)/r.elapsed.Seconds(), r.accepted, r.unavailable,
				100*float64(r.unavailable)/float64(requests), percentiles(r.latencies))
			sequence += r.accepted
			if err := waitForArchive(ctx, *drainTimeout, sequence); err != nil {
				return err
			}
		}
	}
	if *events == 0 {
		return nil
	}

	fmt.Printf("Populating the history site with %d events using %d workers\n", *events, *seedWorkers)
	seed, err := runLoad(ctx, client, load{
		site: "history", id: len(workers) + 2, workers: *seedWorkers,
		events: *events, eventsPerVisitor: *eventsPerVisitor, rich: *rich,
	})
	if err != nil {
		return err
	}
	fmt.Printf("  accepted=%d elapsed=%.2fs HTTP_503_retries=%d\n", seed.accepted, seed.elapsed.Seconds(), seed.unavailable)
	if *rich {
		fmt.Println("  accepted POST latency", percentiles(seed.latencies))
	}
	fmt.Println("Waiting for the SQLite spool to drain into DuckLake")
	if err := waitForArchive(ctx, *drainTimeout, sequence+*events); err != nil {
		return err
	}

	if *seedOnly {
		return nil
	}
	return measureFixture()
}

func runLoad(ctx context.Context, client *http.Client, phase load) (result, error) {
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	results := make(chan result, phase.workers)
	var progress atomic.Int64
	start := time.Now()
	deadline := start.Add(phase.duration)
	for worker := range phase.workers {
		go func() {
			var r result
			defer func() { results <- r }()
			for i := int64(worker); ctx.Err() == nil; i += int64(phase.workers) {
				if phase.events > 0 && i >= phase.events || phase.duration > 0 && !time.Now().Before(deadline) {
					return
				}
				for retries := 0; ; retries++ {
					elapsed, status, err := postEvent(ctx, client, phase, i)
					if err != nil {
						cancel(err)
						return
					}
					if status == http.StatusAccepted {
						r.accepted++
						if phase.events > 0 {
							progress.Add(1)
						}
						if phase.events == 0 || phase.rich {
							r.latencies = append(r.latencies, elapsed)
						}
						break
					}
					r.unavailable++
					if phase.events == 0 {
						break
					}
					if retries >= 60 {
						cancel(fmt.Errorf("event %d still returning HTTP 503 after 60 retries", i))
						return
					}
					select {
					case <-ctx.Done():
						return
					case <-time.After(time.Second):
					}
				}
			}
		}()
	}

	var total result
	ticker := time.NewTicker(15 * time.Second)
	defer ticker.Stop()
	for finished := 0; finished < phase.workers; {
		select {
		case r := <-results:
			finished++
			total.accepted += r.accepted
			total.unavailable += r.unavailable
			total.latencies = append(total.latencies, r.latencies...)
		case <-ticker.C:
			if phase.events > 0 {
				fmt.Printf("  seeded %d / %d events\n", progress.Load(), phase.events)
			}
		}
	}
	total.elapsed = time.Since(start)
	if err := context.Cause(ctx); err != nil {
		return total, err
	}
	if phase.events > 0 && total.accepted != phase.events {
		return total, fmt.Errorf("unexpected accepted event count %d (HTTP 503 responses: %d)", total.accepted, total.unavailable)
	}
	if total.accepted+total.unavailable == 0 {
		return total, fmt.Errorf("no requests completed with %d workers in %s", phase.workers, phase.duration)
	}
	return total, nil
}

func postEvent(ctx context.Context, client *http.Client, phase load, i int64) (time.Duration, int, error) {
	eventsPerVisitor := phase.eventsPerVisitor
	if eventsPerVisitor == 0 {
		eventsPerVisitor = 20
	}
	session := i / eventsPerVisitor
	host := phase.site + "-a.bench.test"
	if session%2 == 1 {
		host = "www." + host
	}
	name := "pageview"
	signup := i%10 == 0
	if phase.eventsPerVisitor != 0 {
		signup = i%10 == 1 && i%eventsPerVisitor != 0
	}
	if signup {
		name = "signup"
	}
	id := fmt.Sprintf("%08x-0000-4000-8000-%012x", phase.id, i)
	page := i % 100
	agent := "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36"
	if phase.rich {
		page = (i*197 + session/7) % 1000
		if signup {
			name = [...]string{"signup", "purchase", "download", "subscribe"}[i/10%4]
		}
		agent = [...]string{agent,
			"Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1",
			"Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0",
		}[session%3]
	}
	body := fmt.Appendf(nil, `{"domain":"%s","url":"https://%s/page/%d","name":"%s","event_id":"%s","session_id":%d,"visitor_id":"00000000-0002-4000-8000-%012x"}`,
		host, host, page, name, id, session, session)
	if phase.rich {
		country := [...]string{"DE", "US", "FR", "GB", "JP", "CA", "AU"}[session%7]
		medium := [...]string{"cpc", "email", "social", "referral", "organic"}[session%5]
		body = fmt.Appendf(body[:len(body)-1], `,"referrer":"https://partner%d.example/","campaign":{"name":"campaign%d","source":"source%d","medium":"%s","content":"creative%d","term":"term%d"},"location":{"country":"%s","region":"region%d","city":"city%d"}}`,
			session%41, session%53, session%13, medium, session%29, session%73, country, session%21, session%91)
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, collectorURL, bytes.NewReader(body))
	if err != nil {
		return 0, 0, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("User-Agent", agent)

	start := time.Now()
	resp, err := client.Do(req)
	if err != nil {
		return 0, 0, fmt.Errorf("POST event: %w", err)
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	elapsed := time.Since(start)
	if err != nil {
		return 0, 0, fmt.Errorf("read POST response: %w", err)
	}
	switch resp.StatusCode {
	case http.StatusAccepted:
		var accepted struct {
			EventID   string `json:"event_id"`
			Duplicate *bool  `json:"duplicate"`
		}
		if err := json.Unmarshal(data, &accepted); err != nil || accepted.EventID != id ||
			accepted.Duplicate == nil || *accepted.Duplicate {
			return 0, 0, fmt.Errorf("expected new acceptance for %s, got %s", id, data)
		}
	case http.StatusServiceUnavailable:
	default:
		return 0, 0, fmt.Errorf("POST event returned HTTP %d: %s", resp.StatusCode, data)
	}
	return elapsed, resp.StatusCode, nil
}

func spoolState(ctx context.Context) (int64, int, error) {
	output, err := exec.CommandContext(ctx, "sqlite3", "-readonly", "-cmd", ".timeout 5000", "-separator", " ",
		spoolPath, "SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'pending'), 0), EXISTS(SELECT 1 FROM pending)").CombinedOutput()
	if err != nil {
		return 0, 0, fmt.Errorf("read SQLite spool: %w: %s", err, output)
	}
	var sequence int64
	var pending int
	_, err = fmt.Sscan(string(output), &sequence, &pending)
	if err != nil {
		return 0, 0, fmt.Errorf("parse SQLite spool state %q: %w", output, err)
	}
	return sequence, pending, nil
}

func waitForArchive(ctx context.Context, timeout time.Duration, expected int64) error {
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	ticker := time.NewTicker(time.Second)
	defer ticker.Stop()
	for {
		sequence, pending, err := spoolState(ctx)
		if err != nil {
			return err
		}
		if sequence != expected {
			return fmt.Errorf("SQLite accepted sequence %d, expected %d", sequence, expected)
		}
		if pending == 0 {
			return nil
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("waiting for DuckLake to archive through sequence %d: %w", expected, ctx.Err())
		case <-ticker.C:
		}
	}
}

func measureReports(ctx context.Context, client *http.Client, to time.Time, lookback int, events, visitors int64, repeats int) error {
	params := url.Values{
		"from":     {to.AddDate(0, 0, -lookback).Format(time.DateOnly)},
		"to":       {to.Format(time.DateOnly)},
		"interval": {"day"},
	}
	fmt.Printf("Reports across %d archived events and %d visitors (%s to %s UTC)\n",
		events, visitors, params.Get("from"), params.Get("to"))

	pages := url.Values{
		"from": params["from"], "to": params["to"], "interval": params["interval"],
		"section": {"pages"}, "measure": {"count"}, "include_funnels": {"false"},
	}
	visible := url.Values{
		"from": params["from"], "to": params["to"], "interval": params["interval"],
		"section": {"visible"}, "measure": {"count"}, "include_funnels": {"false"},
	}
	for _, request := range []struct {
		name, path string
		params     url.Values
	}{
		{"realtime", "realtime", nil},
		{"dashboard_breakdowns", "breakdowns", visible},
		{"stats", "stats", params},
		{"top_pages", "breakdowns", pages},
	} {
		endpoint := reportURL + request.path
		if len(request.params) > 0 {
			endpoint += "?" + request.params.Encode()
		}
		timing := struct {
			Name      string    `json:"name"`
			Endpoint  string    `json:"endpoint"`
			FirstMS   float64   `json:"first_ms"`
			RefreshMS *float64  `json:"warm_refresh_ms,omitempty"`
			RepeatMS  []float64 `json:"repeat_ms"`
		}{Name: request.name, Endpoint: endpoint, RepeatMS: make([]float64, 0, repeats)}
		cache := ""
		if request.path != "realtime" {
			cache = "MISS"
		}
		first, err := measureReport(ctx, client, endpoint, request.path, cache, events, visitors)
		if err != nil {
			return err
		}
		timing.FirstMS = milliseconds(first)
		if cache == "MISS" {
			refresh, err := measureReport(ctx, client, endpoint+"&refresh=true", request.path, "MISS", events, visitors)
			if err != nil {
				return err
			}
			refreshMS := milliseconds(refresh)
			timing.RefreshMS = &refreshMS
			cache = "HIT"
		}
		for range repeats {
			elapsed, err := measureReport(ctx, client, endpoint, request.path, cache, events, visitors)
			if err != nil {
				return err
			}
			timing.RepeatMS = append(timing.RepeatMS, milliseconds(elapsed))
		}
		if err := json.NewEncoder(os.Stdout).Encode(timing); err != nil {
			return err
		}
	}
	return nil
}

func measureReport(ctx context.Context, client *http.Client, endpoint, report, cache string, events, visitors int64) (time.Duration, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return 0, err
	}
	start := time.Now()
	resp, err := client.Do(req)
	if err != nil {
		return 0, fmt.Errorf("GET %s: %w", report, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	elapsed := time.Since(start)
	if err != nil {
		return 0, fmt.Errorf("read %s response: %w", report, err)
	}
	if resp.StatusCode != http.StatusOK {
		return 0, fmt.Errorf("GET %s returned HTTP %d: %s", report, resp.StatusCode, body)
	}
	if got := resp.Header.Get("X-Bucketstream-Report-Cache"); got != cache {
		return 0, fmt.Errorf("expected %s cache status %q, got %q", report, cache, got)
	}
	var payload struct {
		Approximate bool                       `json:"approximate_visitors"`
		Events      int64                      `json:"events"`
		Visitors    int64                      `json:"unique_visitors"`
		Window      int                        `json:"window_seconds"`
		RolledUp    bool                       `json:"rolled_up"`
		Sections    map[string]json.RawMessage `json:"sections"`
	}
	if err := json.Unmarshal(body, &payload); err != nil {
		return 0, fmt.Errorf("decode %s response: %w", report, err)
	}
	switch report {
	case "realtime":
		if payload.Window <= 0 {
			return 0, fmt.Errorf("expected a realtime report with a positive window")
		}
	case "stats":
		tolerance := int64(0)
		if payload.Approximate {
			// Allow three nominal standard errors plus rounding for small fixtures.
			tolerance = visitors/20 + 1
		}
		if payload.Events != events || payload.Visitors < visitors-tolerance || payload.Visitors > visitors+tolerance || payload.RolledUp {
			return 0, fmt.Errorf("expected %d raw events and %d visitors, got %d events and %d visitors (rolled_up=%t)",
				events, visitors, payload.Events, payload.Visitors, payload.RolledUp)
		}
	case "breakdowns":
		if len(payload.Sections) == 0 || payload.RolledUp {
			return 0, fmt.Errorf("expected raw-history breakdown sections")
		}
	}
	return elapsed, nil
}

func percentiles(samples []time.Duration) string {
	if len(samples) == 0 {
		return "n/a"
	}
	slices.Sort(samples)
	nearestRank := func(p int) float64 {
		return milliseconds(samples[(p*len(samples)+99)/100-1])
	}
	return fmt.Sprintf("p50=%.2fms p95=%.2fms p99=%.2fms", nearestRank(50), nearestRank(95), nearestRank(99))
}

func milliseconds(d time.Duration) float64 {
	return float64(d) / float64(time.Millisecond)
}
