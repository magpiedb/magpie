# Changelog

## Unreleased

- The query editor runs the query again only when a box changed, not each time you leave it.

## 0.1.2 (2026-12-20)

No change for a user. The programs are the ones of 0.1.1, built with Go 1.27.5.

- `go.mod` asks for Go 1.27.3 again and names 1.27.5 as the Go to build with (`toolchain`). Grafana's catalog check runs Go 1.27.4 and could not read the source of 0.1.1, which asked for 1.27.5.

## 0.1.1 (2026-12-20)

No change for a user. For the checks of Grafana's catalog:

- Built with Go 1.27.5 and `golang.org/x/net` 0.65.0: `govulncheck` found 7 known faults of Go 1.27.3 and `x/net` 0.63.0 in 0.1.0, and finds none now.
- Traces, sort by cost: the limit is checked where it becomes a count (`gosec` G115). It was 1 or more there before too.

## 0.1.0 (2026-12-15)

The first version:

- Query types Search, Traces, Trace, Metrics and Stats, with the filter builder and a code mode.
- Template variables and alert rules.
- "Save & test" that says what is wrong.
- Three dashboards: "Magpie — Overview", "Magpie — Cost" and "Magpie — On-call".
- Number tiles that stay dark: the number takes the alert colour. Runs, failed runs, tokens and cost have a line of their bars under them (tokens and cost: with a `magpie-server` 0.2.0 or newer).

Needs Grafana 12.3.0 or newer and `magpie-server` 0.1.0 or newer. The search words need 0.2.0.
