import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { formatStarCount, getStarCount } from "../src/data/github-stars.ts";

describe("github-stars helper", () => {
  it("formats compact star counts without overstating", () => {
    assert.equal(formatStarCount(0), "0");
    assert.equal(formatStarCount(42), "42");
    assert.equal(formatStarCount(999), "999");
    assert.equal(formatStarCount(1000), "1k");
    assert.equal(formatStarCount(1299), "1.2k");
    assert.equal(formatStarCount(23450), "23.4k");
    assert.equal(formatStarCount(99999), "99.9k");
    assert.equal(formatStarCount(100000), "100k");
    assert.equal(formatStarCount(123999), "123k");
    assert.equal(formatStarCount(1000000), "1m");
    assert.equal(formatStarCount(1299999), "1.2m");
  });

  it("handles invalid or negative numbers fail-closed", () => {
    assert.equal(formatStarCount(-5), "0");
    assert.equal(formatStarCount(Number.NaN), "0");
    assert.equal(formatStarCount(Number.POSITIVE_INFINITY), "0");
  });

  it("returns null immediately when EASYHUB_DOCS_OFFLINE=1", async () => {
    const prev = process.env.EASYHUB_DOCS_OFFLINE;
    process.env.EASYHUB_DOCS_OFFLINE = "1";
    try {
      const count = await getStarCount();
      assert.equal(count, null);
    } finally {
      if (prev === undefined) delete process.env.EASYHUB_DOCS_OFFLINE;
      else process.env.EASYHUB_DOCS_OFFLINE = prev;
    }
  });

  it("fails closed on HTTP errors, malformed payloads, and oversized responses", async () => {
    const prevOffline = process.env.EASYHUB_DOCS_OFFLINE;
    const origFetch = globalThis.fetch;
    delete process.env.EASYHUB_DOCS_OFFLINE;

    const runCase = async (tag, mockResponse) => {
      globalThis.fetch = async () => mockResponse;
      const mod = await import(`../src/data/github-stars.ts?case=${tag}`);
      return mod.getStarCount();
    };

    try {
      assert.equal(await runCase("http500", new Response("err", { status: 500 })), null);
      assert.equal(await runCase("badjson", new Response("{not-json", { status: 200 })), null);
      assert.equal(
        await runCase("negative", new Response(JSON.stringify({ stargazers_count: -1 }), { status: 200 })),
        null,
      );
      assert.equal(
        await runCase("float", new Response(JSON.stringify({ stargazers_count: 12.5 }), { status: 200 })),
        null,
      );
      assert.equal(
        await runCase(
          "oversized",
          new Response("x".repeat(300_000), {
            status: 200,
            headers: { "content-length": "300000" },
          }),
        ),
        null,
      );
      assert.equal(
        await runCase("valid", new Response(JSON.stringify({ stargazers_count: 1337 }), { status: 200 })),
        1337,
      );
    } finally {
      globalThis.fetch = origFetch;
      if (prevOffline === undefined) delete process.env.EASYHUB_DOCS_OFFLINE;
      else process.env.EASYHUB_DOCS_OFFLINE = prevOffline;
    }
  });
});
