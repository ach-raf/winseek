import { test } from "node:test";
import assert from "node:assert/strict";
import { externalTarget } from "./externalLinks.ts";

test("externalTarget accepts web and mail links", () => {
  assert.equal(externalTarget("https://example.com/a?b=1#c"), "https://example.com/a?b=1#c");
  assert.equal(externalTarget("http://example.com"), "http://example.com");
  assert.equal(externalTarget("HTTPS://EXAMPLE.COM"), "HTTPS://EXAMPLE.COM");
  assert.equal(externalTarget("mailto:someone@example.com"), "mailto:someone@example.com");
  assert.equal(externalTarget("  https://example.com  "), "https://example.com", "the URL is trimmed");
});

test("externalTarget refuses everything that must stay in the app", () => {
  for (const href of [
    null,
    undefined,
    "",
    "   ",
    "#heading",
    "./notes.md",
    "/etc/passwd",
    "example.com",
    "file:///C:/Windows/System32/calc.exe",
    "javascript:alert(1)",
    "https://",
    "mailto:",
    "ftp://example.com",
  ]) {
    assert.equal(externalTarget(href), null, `${href} must not open in the browser`);
  }
});
