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


def fmt_ms(val) -> str:
    if val is None:
        return c("grey", "n/a")
    val = float(val)
    if val < 1:
        return c("green", f"{val * 1000:.0f}µs")
    if val < 10:
        return c("green", f"{val:.2f}ms")
    if val < 100:
        return c("yellow", f"{val:.2f}ms")
    return c("red", f"{val:.2f}ms")


def fmt_rate(val, *, invert: bool = False) -> str:
    """Format a 0.0–1.0 rate as percentage. invert=True means lower is better."""
    if val is None:
        return c("grey", "n/a")
    pct = float(val) * 100
    if invert:
        colour = "green" if pct < 1 else ("yellow" if pct < 5 else "red")
    else:
        colour = "green" if pct > 95 else ("yellow" if pct > 80 else "red")
    return c(colour, f"{pct:.2f}%")


def fmt_count(val) -> str:
    if val is None:
        return c("grey", "n/a")
    return f"{float(val):,.0f}"


def section(title: str) -> None:
    print(f"\n  {c('bold', title)}")
    print(f"  {'─' * 40}")


def row(label: str, value: str, width: int = 32) -> None:
    padding = width - len(label)
    print(f"    {label}{' ' * max(padding, 1)}{value}")


# k6 --summary-export metrics are flat dicts with keys like:
#   avg, min, med, max, p(90), p(95), p(99), count, rate, value, passes, fails
def get(m: dict, *keys):
    for k in keys:
        if k in m:
            return m[k]
    return None


def main(path: str) -> int:
    text = Path(path).read_text()
    data = json.loads(text)
    metrics = data.get("metrics", {})

    # ── Request counts ──────────────────────────────────────────────────────
    section("Request Counts")
    reqs = metrics.get("http_reqs", {})
    row("Total requests:", fmt_count(get(reqs, "count")))
    row("Request rate (RPS):", f"{get(reqs, 'rate') or 0:.1f} req/s")

    fails = metrics.get("http_req_failed", {})
    fail_value = get(fails, "value")
    row("Error rate:", fmt_rate(fail_value, invert=True))

    # ── Latency ─────────────────────────────────────────────────────────────
    section("Request Duration (http_req_duration)")
    dur = metrics.get("http_req_duration", {})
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

    # ── Threshold results ────────────────────────────────────────────────────
    # k6 embeds thresholds per metric as metric["thresholds"] = {expr: bool}
    # false means breached
    threshold_results: list[tuple[str, str, bool]] = []
    for metric_name, metric_data in metrics.items():
        thresholds = metric_data.get("thresholds")
        if not thresholds:
            continue
        for expr, ok in thresholds.items():
            # In k6 summary JSON: false means the threshold was NOT breached (passed)
            # Actually: the boolean value in the JSON indicates if it was breached
            # k6 sets the threshold value to true when FAILED (breached)
            passed = not ok  # ok=true means breached in k6 summary JSON
            threshold_results.append((metric_name, expr, passed))

    if threshold_results:
        section("Thresholds")
        all_passed = True
        for metric_name, expr, passed in sorted(threshold_results):
            symbol = c("green", "✓") if passed else c("red", "✗")
            status = c("green", "PASSED") if passed else c("red", "BREACHED")
            row(f"{symbol} {metric_name}: {expr}", status)
            if not passed:
                all_passed = False
        print()
        if all_passed:
            print(f"  {c('green', '✓ All thresholds met')}")
        else:
            print(f"  {c('red', '✗ One or more thresholds breached')}")

    # ── Check results (from root_group) ──────────────────────────────────────
    root_checks = data.get("root_group", {}).get("checks", {})
    if root_checks:
        section("Checks")
        total_passes = 0
        total_fails = 0
        for check_name, check_data in root_checks.items():
            p = check_data.get("passes", 0)
            f = check_data.get("fails", 0)
            total_passes += p
            total_fails += f
            symbol = c("green", "✓") if f == 0 else c("red", "✗")
            row(
                f"{symbol} {check_name}:",
                f"{c('green', str(p))} passed, {c('red', str(f))} failed",
            )
        total = total_passes + total_fails
        rate = total_passes / total if total > 0 else 0
        row("Overall pass rate:", fmt_rate(rate))

    # ── Custom metrics ───────────────────────────────────────────────────────
    BUILTIN = {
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
        "http_req_duration{expected_response:true}",
    }
    custom = {k: v for k, v in metrics.items() if k not in BUILTIN}
    if custom:
        section("Custom Metrics")
        for name, m in sorted(custom.items()):
            if "avg" in m:
                row(
                    f"{name}:",
                    f"avg={fmt_ms(m['avg'])}  p95={fmt_ms(m.get('p(95)'))}  max={fmt_ms(m.get('max'))}",
                )
            elif "value" in m and "rate" in m:
                # Rate metric (e.g. errors) — show as percentage
                row(f"{name}:", fmt_rate(m["value"], invert=True))
            elif "count" in m and "rate" in m:
                # Counter — show count and rate
                row(f"{name}:", f"{fmt_count(m['count'])} total ({m['rate']:.1f}/s)")
            elif "count" in m:
                row(f"{name}:", fmt_count(m["count"]))

    # ── Data transfer ────────────────────────────────────────────────────────
    section("Data Transfer")
    sent = metrics.get("data_sent", {})
    recv = metrics.get("data_received", {})

    def fmt_bytes(b):
        if b is None:
            return c("grey", "n/a")
        b = float(b)
        for unit in ["B", "KB", "MB", "GB"]:
            if b < 1024:
                return f"{b:.1f} {unit}"
            b /= 1024
        return f"{b:.1f} TB"

    row("Sent:", fmt_bytes(sent.get("count")))
    row("Received:", fmt_bytes(recv.get("count")))
    row(
        "Recv rate:",
        f"{fmt_bytes(recv.get('rate'))}/s" if recv.get("rate") else c("grey", "n/a"),
    )

    print()
    return 0


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print(f"Usage: {sys.argv[0]} <summary.json>", file=sys.stderr)
        sys.exit(1)
    sys.exit(main(sys.argv[1]))
