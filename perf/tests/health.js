// Performance test: health endpoint
// Baseline latency and throughput for the simplest possible route.
import http from "k6/http";
import { check, sleep } from "k6";
import { Rate, Trend } from "k6/metrics";

const BASE_URL = __ENV.BASE_URL || "http://gilmore:8080";

const errorRate = new Rate("errors");
const latency = new Trend("health_latency", true);

export const options = {
  scenarios: {
    warmup: {
      executor: "constant-vus",
      vus: 5,
      duration: "10s",
      tags: { scenario: "warmup" },
    },
    sustained_load: {
      executor: "constant-vus",
      vus: 50,
      duration: "30s",
      startTime: "10s",
      tags: { scenario: "sustained" },
    },
    spike: {
      executor: "ramping-vus",
      startVUs: 0,
      stages: [
        { duration: "5s", target: 200 },
        { duration: "10s", target: 200 },
        { duration: "5s", target: 0 },
      ],
      startTime: "40s",
      tags: { scenario: "spike" },
    },
  },
  thresholds: {
    http_req_failed: ["rate<0.01"],           // <1% error rate
    http_req_duration: ["p(95)<100"],         // 95th pct < 100ms
    http_req_duration: ["p(99)<250"],         // 99th pct < 250ms
  },
};

export default function () {
  const res = http.get(`${BASE_URL}/health`);

  const ok = check(res, {
    "status 200": (r) => r.status === 200,
    "has status field": (r) => {
      try {
        return JSON.parse(r.body).status === "ok";
      } catch {
        return false;
      }
    },
  });

  errorRate.add(!ok);
  latency.add(res.timings.duration);

  sleep(0.01);
}
