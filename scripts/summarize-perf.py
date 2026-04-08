#!/usr/bin/env python3
"""
scripts/summarize-perf.py

Pretty-prints a k6 --summary-export JSON file to the terminal.

Usage:
    python3 scripts/summarize-perf.py perf/results/summary-mixed-20240101T120000.json
    # or via run-performance-tests.sh which calls it automatically
"""

import json
import sys
from pathlib import Path


ANSI = {
    "bold": "\033[1m",
    "reset": "\033[0m",
    "green": "\033[0;32m",
    "red": "\033[0;31m",
    "yellow": "\033[1;33m",
    "cyan": "\033[0;36m",
    "grey": "\033[0;90m",
}


def c(colour: str, text: str) -> str:
    return f"{ANSI.get(colour, '')}{text}{ANSI['reset']}"


def fmt_ms(val: float | None) -> str:
    if val is None:
        return c("grey", "n/a")
    if val < 1:
        return c("green", f"{val * 1000:.2f}µs")
    if val < 10:
        return c("green", f"{val:.2f}ms")
    if val < 100:
        return c("yellow", f"{val:.2f}ms")
    return c("red", f"{val:.2f}ms")


def fmt_rate(val: float | None, *, invert: bool = False) -> str:
    """Format a rate (0.0–1.0) as a percentage. invert=True means lower is better."""
    if val is None:
        return c("grey", "n/a")
    pct = val * 100
    if invert:
        colour = "green" if pct < 1 else ("yellow" if pct < 5 else "red")
    else:
        colour = "green" if pct > 95 else ("yellow" if pct > 80 else "red")
    return c(colour, f"{pct:.2f}%")


def fmt_count(val: float | None) -> str:
    if val is None:
        return c("grey", "n/a")
    return f"{val:,.0f}"


def section(title: str) -> None:
    print(f"\n  {c('bold', title)}")
    print(f"  {'─' * 40}")


def row(label: str, value: str, width: int = 32) -> None:
    padding = width - len(label)
    print(f"    {label}{' ' * max(padding, 1)}{value}")


def main(path: str) -> int:
    data = json.loads(Path(path).read_text())

    metrics = data.get("metrics", {})

    # ── Request counts ──────────────────────────────────────────────────────
    section("Request Counts")
    reqs = metrics.get("http_reqs", {}).get("values", {})
    row("Total requests:", fmt_count(reqs.get("count")))
    row("Request rate (RPS):", f"{reqs.get('rate', 0):.2f} req/s")

    fails = metrics.get("http_req_failed", {}).get("values", {})
    row("Failed requests:", fmt_rate(fails.get("rate"), invert=True))

    # ── Latency ─────────────────────────────────────────────────────────────
    section("Request Duration (http_req_duration)")
    dur = metrics.get("http_req_duration", {}).get("values", {})
    for label, key in [
        ("min:", "min"),
        ("avg:", "avg"),
        ("median:", "med"),
        ("p90:", "p(90)"),
        ("p95:", "p(95)"),
        ("p99:", "p(99)"),
        ("max:", "max"),
    ]:
        row(label, fmt_ms(dur.get(key)))

    # ── Custom metrics (if any) ──────────────────────────────────────────────
    custom = {
        k: v
        for k, v in metrics.items()
        if k
        not in {
            "http_reqs",
            "http_req_failed",
            "http_req_duration",
            "http_req_blocked",
            "http_req_connecting",
            "http_req_tls_handshaking",
            "http_req_sending",
            "http_req_receiving",
            "http_req_waiting",
            "data_received",
            "data_sent",
            "iteration_duration",
            "iterations",
            "vus",
            "vus_max",
            "checks",
        }
    }
    if custom:
        section("Custom Metrics")
        for name, metric in sorted(custom.items()):
            vals = metric.get("values", {})
            if "rate" in vals:
                row(f"{name}:", fmt_rate(vals["rate"]))
            elif "p(95)" in vals:
                row(f"{name} p95:", fmt_ms(vals.get("p(95)")))
            elif "avg" in vals:
                row(f"{name} avg:", fmt_ms(vals.get("avg")))
            elif "count" in vals:
                row(f"{name}:", fmt_count(vals.get("count")))

    # ── Checks ───────────────────────────────────────────────────────────────
    section("Checks")
    checks = metrics.get("checks", {}).get("values", {})
    total = int(checks.get("passes", 0) + checks.get("fails", 0))
    passes = int(checks.get("passes", 0))
    fails_count = int(checks.get("fails", 0))
    rate = checks.get("rate", 0)
    row("Passed:", c("green", f"{passes:,} / {total:,}"))
    row("Failed:", c("red" if fails_count else "green", f"{fails_count:,}"))
    row("Pass rate:", fmt_rate(rate))

    # ── Thresholds ───────────────────────────────────────────────────────────
    root_pass = data.get("root_group", {}).get("checks", [])
    thresholds_data = data.get("thresholds", {})
    if thresholds_data:
        section("Thresholds")
        all_passed = True
        for name, t in thresholds_data.items():
            passed = not t.get("ok") is False  # k6 sets ok=false on breach
            ok = t.get("ok", True)
            symbol = c("green", "✓") if ok else c("red", "✗")
            row(f"{symbol} {name}:", c("green", "OK") if ok else c("red", "BREACHED"))
            if not ok:
                all_passed = False
        print()
        if all_passed:
            print(f"  {c('green', '✓ All thresholds met')}")
        else:
            print(f"  {c('red', '✗ One or more thresholds breached')}")

    # ── Data transfer ────────────────────────────────────────────────────────
    section("Data Transfer")
    sent = metrics.get("data_sent", {}).get("values", {})
    recv = metrics.get("data_received", {}).get("values", {})

    def fmt_bytes(b):
        if b is None:
            return c("grey", "n/a")
        for unit in ["B", "KB", "MB", "GB"]:
            if b < 1024:
                return f"{b:.1f} {unit}"
            b /= 1024
        return f"{b:.1f} TB"

    row("Sent:", fmt_bytes(sent.get("count")))
    row("Received:", fmt_bytes(recv.get("count")))

    print()
    return 0


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print(f"Usage: {sys.argv[0]} <summary.json>", file=sys.stderr)
        sys.exit(1)
    sys.exit(main(sys.argv[1]))
