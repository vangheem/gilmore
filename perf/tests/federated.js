// Performance test: federated user endpoint
// Tests the most complex path: fan-out to users + reviews + products services,
// parallel fetches, schema merging, and response composition.
import http from "k6/http";
import { check, sleep } from "k6";
import { Rate, Trend } from "k6/metrics";

const BASE_URL = __ENV.BASE_URL || "http://gilmore:8080";

const errorRate = new Rate("errors");
const federatedLatency = new Trend("federated_latency", true);
const listLatency = new Trend("list_latency", true);

const USER_IDS = ["1", "2", "3"];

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
      vus: 20,
      duration: "30s",
      startTime: "10s",
      tags: { scenario: "sustained" },
    },
    spike: {
      executor: "ramping-vus",
      startVUs: 0,
      stages: [
        { duration: "5s", target: 100 },
        { duration: "10s", target: 100 },
        { duration: "5s", target: 0 },
      ],
      startTime: "40s",
      tags: { scenario: "spike" },
    },
  },
  thresholds: {
    http_req_failed: ["rate<0.01"],
    http_req_duration: ["p(95)<500"],         // federated fan-out allows more latency
    http_req_duration: ["p(99)<1000"],
  },
};

export default function () {
  // Pick a random user ID
  const userId = USER_IDS[Math.floor(Math.random() * USER_IDS.length)];

  // GET /users/{id} — federated: merges users + reviews + products
  const single = http.get(`${BASE_URL}/users/${userId}`);
  const singleOk = check(single, {
    "single user status 200": (r) => r.status === 200,
    "single user has id": (r) => {
      try {
        const body = JSON.parse(r.body);
        return typeof body.id === "string";
      } catch {
        return false;
      }
    },
    "single user has name": (r) => {
      try {
        const body = JSON.parse(r.body);
        return typeof body.name === "string";
      } catch {
        return false;
      }
    },
  });
  errorRate.add(!singleOk);
  federatedLatency.add(single.timings.duration);

  sleep(0.05);

  // GET /users — list endpoint
  const list = http.get(`${BASE_URL}/users`);
  const listOk = check(list, {
    "list status 200": (r) => r.status === 200,
    "list has items": (r) => {
      try {
        const body = JSON.parse(r.body);
        return Array.isArray(body.items) && body.items.length > 0;
      } catch {
        return false;
      }
    },
  });
  errorRate.add(!listOk);
  listLatency.add(list.timings.duration);

  sleep(0.05);
}
