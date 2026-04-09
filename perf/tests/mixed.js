// Performance test: mixed realistic workload
// Simulates a realistic mix of traffic hitting different endpoints
// concurrently to measure overall gateway throughput and latency under load.
import http from "k6/http";
import { check, group, sleep } from "k6";
import { Rate, Trend, Counter } from "k6/metrics";

const BASE_URL = __ENV.BASE_URL || "http://gilmore:8080";

const errorRate = new Rate("errors");
const requestsTotal = new Counter("requests_total");

export const options = {
  scenarios: {
    // Ramp up to steady-state, hold, then ramp down
    mixed_traffic: {
      executor: "ramping-vus",
      startVUs: 1,
      stages: [
        { duration: "15s", target: 30 },   // ramp up
        { duration: "60s", target: 30 },   // steady state
        { duration: "15s", target: 60 },   // second peak
        { duration: "30s", target: 60 },   // hold peak
        { duration: "10s", target: 0 },    // ramp down
      ],
      tags: { scenario: "mixed" },
    },
  },
  thresholds: {
    // Only count unexpected errors (our custom metric), not intentional 404s
    errors: ["rate<0.01"],
    http_req_duration: ["p(90)<300", "p(95)<500", "p(99)<1000"],
  },
};

const USER_IDS = ["1", "2", "3"];

export default function () {
  // Weighted distribution of request types (mimics real traffic)
  const roll = Math.random();

  if (roll < 0.3) {
    // 30%: health checks (monitoring, load balancers)
    group("health", () => {
      const res = http.get(`${BASE_URL}/health`);
      const ok = check(res, { "health 200": (r) => r.status === 200 });
      errorRate.add(!ok);
      requestsTotal.add(1);
    });
  } else if (roll < 0.55) {
    // 25%: single user fetch (most common user-facing call)
    group("single_user", () => {
      const id = USER_IDS[Math.floor(Math.random() * USER_IDS.length)];
      const res = http.get(`${BASE_URL}/users/${id}`);
      const ok = check(res, {
        "user 200": (r) => r.status === 200,
        "user has id": (r) => {
          try { return !!JSON.parse(r.body).id; } catch { return false; }
        },
      });
      errorRate.add(!ok);
      requestsTotal.add(1);
    });
  } else if (roll < 0.75) {
    // 20%: user list
    group("list_users", () => {
      const res = http.get(`${BASE_URL}/users`);
      const ok = check(res, {
        "list 200": (r) => r.status === 200,
        "list non-empty": (r) => {
          try { return JSON.parse(r.body).items.length > 0; } catch { return false; }
        },
      });
      errorRate.add(!ok);
      requestsTotal.add(1);
    });
  } else if (roll < 0.90) {
    // 15%: unknown route → 404 (bad clients, bots)
    // Use responseType: "none" to mark this as an intentional non-2xx request
    // so it doesn't inflate http_req_failed (we check the status explicitly).
    group("not_found", () => {
      const res = http.get(`${BASE_URL}/nonexistent`, {
        tags: { expected_response: "false" },
      });
      const ok = check(res, { "404 expected": (r) => r.status === 404 });
      errorRate.add(!ok);
      requestsTotal.add(1);
    });
  } else {
    // 10%: batch — parallel requests (simulates client-side aggregation)
    group("batch", () => {
      const responses = http.batch([
        { method: "GET", url: `${BASE_URL}/users/1` },
        { method: "GET", url: `${BASE_URL}/users/2` },
        { method: "GET", url: `${BASE_URL}/health` },
      ]);
      let allOk = true;
      for (const res of responses) {
        if (res.status !== 200) allOk = false;
      }
      errorRate.add(!allOk);
      requestsTotal.add(responses.length);
    });
  }

  sleep(Math.random() * 0.1); // 0–100ms think time
}
