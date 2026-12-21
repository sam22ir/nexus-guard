import assert from "node:assert/strict";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import { makeNexusServer } from "./nexus-server.mjs";
import { summarizeLinkedServices } from "./linked-services.mjs";

async function workspace(t, manifest) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "nexus-links-test-"));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  await fs.mkdir(path.join(dir, ".nexus"), { recursive: true });
  await fs.writeFile(path.join(dir, ".nexus", "project.json"), JSON.stringify(manifest));
  return dir;
}

async function session(t, dir, { getToken } = {}) {
  const [serverSide, clientSide] = InMemoryTransport.createLinkedPair();
  const server = makeNexusServer({
    workspace: dir,
    getToken: getToken ?? (async () => "fake-token"),
    connectProvider: async () => ({ listTools: async () => ({ tools: [] }), callTool: async () => ({ content: [] }), close: async () => {} }),
  });
  const client = new Client({ name: "test", version: "1.0.0" }, { capabilities: {} });
  await server.connect(serverSide);
  await client.connect(clientSide);
  t.after(async () => { await client.close(); await server.close(); });
  return client;
}

const koupaManifest = {
  project: "Koupa", project_id: "koupa",
  connections: { supabase: { target: "koupa-dev", project_ref: "kouparef", connection_id: "koupa-connection", method: "mcp", status: "connected" } },
};

test("a refusal for an unlinked service ends with the link that opens its binding", async (t) => {
  const dir = await workspace(t, koupaManifest);
  const client = await session(t, dir);
  const result = await client.callTool({ name: "nexus.execute", arguments: { provider: "github", operation: "list_issues", arguments: {} } });
  const text = result.content[0].text;
  assert.equal(result.isError, true);
  assert.match(text, /nexus:\/\/project\/koupa\/link\/github/);
});

test("a refusal for a missing login ends with the accounts link", async (t) => {
  const dir = await workspace(t, koupaManifest);
  const client = await session(t, dir, {
    getToken: async () => { throw new Error("Approval token is missing."); },
  });
  const result = await client.callTool({ name: "supabase__list_tables", arguments: {} });
  const text = JSON.stringify(result);
  assert.match(text, /No Supabase login is saved/);
  assert.match(text, /nexus:\/\/accounts/);
});

test("nexus.context lists linked services and their limits without any secret", async (t) => {
  const dir = await workspace(t, koupaManifest);
  const client = await session(t, dir);
  const result = await client.callTool({ name: "nexus.context", arguments: {} });
  const body = JSON.parse(result.content[0].text);
  assert.equal(body.linked_services.length, 1);
  const [service] = body.linked_services;
  assert.equal(service.provider, "supabase");
  assert.equal(service.linked, true);
  assert.equal(service.limits.scope.label, "account");
  assert.equal(service.limits.scope.narrowed, false);
  assert.match(service.limits.writes, /read-only/);
  assert.doesNotMatch(result.content[0].text, /fake-token/);
});

test("linked service summary reports narrowed scope and allowed writes, and skips unlinked entries as not linked", async () => {
  const context = {
    status: "ready", project_id: "koupa", environment: "development",
    connections: [
      { provider: "supabase", status: "connected", connection_id: "c1", target: "t" },
      { provider: "notion", status: "disconnected", connection_id: "c2", target: "" },
      { provider: "linear", status: "connected", connection_id: "c3", target: "x" },
    ],
  };
  const grants = new Set(["koupa:c1"]);
  const scopes = new Map([["koupa:c1", "kouparef"]]);
  const services = await summarizeLinkedServices(context, {
    readGrant: async (p, c) => grants.has(`${p}:${c}`),
    readScope: async (p, c) => scopes.get(`${p}:${c}`) ?? null,
  });
  assert.equal(services[0].limits.scope.value, "kouparef");
  assert.equal(services[0].limits.scope.narrowed, true);
  assert.equal(services[0].limits.writes, "allowed by the developer");
  assert.equal(services[1].linked, false);
  assert.equal(services[1].limits.writes, "read-only unless the developer allows changes");
  assert.equal(services[2].limits.scope.label, "account", "no scope spec means the whole account");
  assert.deepEqual(await summarizeLinkedServices({ status: "unresolved" }), []);
});
