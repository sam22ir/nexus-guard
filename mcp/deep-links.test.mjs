import assert from "node:assert/strict";
import test from "node:test";
import { accountsLinkUrl, loginMissingHint, notLinkedHint, parseDeepLink, projectLinkUrl } from "./deep-links.mjs";

test("builds project link URLs only from safe ids and provider slugs", () => {
  assert.equal(projectLinkUrl("koupa", "supabase"), "nexus://project/koupa/link/supabase");
  assert.equal(projectLinkUrl("koupa", " GitHub "), "nexus://project/koupa/link/github");
  assert.equal(projectLinkUrl("../x", "supabase"), null);
  assert.equal(projectLinkUrl("koupa", "git/hub"), null);
  assert.equal(projectLinkUrl("koupa", ""), null);
  assert.equal(projectLinkUrl(undefined, "supabase"), null);
  assert.equal(accountsLinkUrl(), "nexus://accounts");
});

test("refusal text carries the matching link, or nothing when the link is unsafe", () => {
  assert.equal(notLinkedHint("koupa", "github"), " To link it, open nexus://project/koupa/link/github in Nexus Guard, then retry.");
  assert.equal(notLinkedHint("bad id", "github"), "");
  assert.equal(loginMissingHint(), " To sign in, open nexus://accounts in Nexus Guard, then retry.");
});

test("parses valid deep links", () => {
  assert.deepEqual(parseDeepLink("nexus://project/koupa/link/supabase"), { kind: "project-link", projectId: "koupa", provider: "supabase" });
  assert.deepEqual(parseDeepLink("nexus://accounts"), { kind: "accounts" });
  assert.deepEqual(parseDeepLink("nexus://accounts/"), { kind: "accounts" });
});

test("refuses malformed, foreign or smuggled deep links", () => {
  const bad = [
    "https://project/koupa/link/supabase",
    "nexus://project/koupa/link",
    "nexus://project/koupa/link/supabase/extra",
    "nexus://project/koupa/unlink/supabase",
    "nexus://project/../link/supabase",
    "nexus://project/koupa/link/Supabase",
    "nexus://project/koupa/link/supa%2fbase",
    "nexus://project/koupa/link/supabase?x=1",
    "nexus://project/koupa/link/supabase#x",
    "nexus://user:pw@project/koupa/link/supabase",
    "nexus://project:99/koupa/link/supabase",
    "nexus://accounts?next=evil",
    "nexus://settings",
    "nexus://project/koupa/link/" + "a".repeat(41),
    "not a url",
    "",
  ];
  for (const raw of bad) assert.equal(parseDeepLink(raw), null, raw);
  assert.equal(parseDeepLink(42), null);
  assert.equal(parseDeepLink("nexus://accounts/" + "x".repeat(600)), null);
});
