// Paper §10 (blocking verify): Nexus learns an agent's working directory from
// MCP roots when no explicit workspace is sent. Explicit workspace always wins;
// zero/multiple/changed roots are refused, never guessed (paper §7).
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { ListRootsRequestSchema } from "@modelcontextprotocol/sdk/types.js";
import { pickWorkspaceFromRoots } from "./nexus-server.mjs";
import { createNexusHttpServer } from "./nexus-http-server.mjs";

async function workspace(t) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "nexus-roots-"));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  await fs.mkdir(path.join(dir, ".nexus"), { recursive: true });
  // Registered project: roots only bind to folders inside a registered project.
  await fs.writeFile(path.join(dir, ".nexus", "project.json"), JSON.stringify({ project: "Roots test" }));
  return dir;
}

/** A folder that Nexus has NOT registered (no .nexus/project.json anywhere above it). */
async function unregistered(t) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "nexus-unreg-"));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  return dir;
}

async function boot(t) {
  const server = createNexusHttpServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  return `http://127.0.0.1:${server.address().port}/mcp`;
}

/** Connect an MCP client that answers roots/list from a mutable `state.roots`. */
async function connect(t, url, state) {
  const client = new Client({ name: "roots-probe", version: "0.0.1" }, { capabilities: { roots: { listChanged: true } } });
  state.calls = 0;
  client.setRequestHandler(ListRootsRequestSchema, async () => {
    state.calls += 1;
    return { roots: state.roots.map((dir) => ({ uri: pathToFileURL(dir).href })) };
  });
  await client.connect(new StreamableHTTPClientTransport(new URL(url)));
  t.after(() => client.close());
  return client;
}

const call = (client) => client.callTool({ name: "nexus.context", arguments: {} });
const auditExists = (dir) => fs.access(path.join(dir, ".nexus", "audit.log")).then(() => true, () => false);

test("pickWorkspaceFromRoots: exactly one absolute file root, nothing else", () => {
  // Absolute on this system: /tmp/a here, C:\tmp\a on Windows.
  const a = path.resolve("/tmp/a");
  const uriA = pathToFileURL(a).href;
  assert.deepEqual(pickWorkspaceFromRoots([{ uri: uriA }]), { ok: true, workspace: a });
  assert.deepEqual(pickWorkspaceFromRoots([{ uri: uriA }, { uri: `${uriA}/` }]), { ok: true, workspace: a });
  assert.equal(pickWorkspaceFromRoots([]).ok, false);
  assert.equal(pickWorkspaceFromRoots(undefined).ok, false);
  assert.equal(pickWorkspaceFromRoots([{ uri: "https://example.com/x" }, { uri: "ssh://h/p" }]).ok, false);
  assert.equal(pickWorkspaceFromRoots([{ uri: "file://remote-host/tmp/a" }]).ok, false, "another machine's folder");
  assert.equal(pickWorkspaceFromRoots([{ uri: uriA }, { uri: pathToFileURL(path.resolve("/tmp/b")).href }]).ok, false);
  assert.equal(pickWorkspaceFromRoots([{ uri: 42 }, null]).ok, false);
});

test("global (roots) connection from an unregistered folder is refused and writes nothing", async (t) => {
  const url = await boot(t);
  const dir = await unregistered(t);
  const client = await connect(t, url, { roots: [dir] });
  const res = await call(client);
  assert.equal(res.isError, true);
  assert.match(JSON.stringify(res), /not inside a Nexus project/);
  assert.equal(await auditExists(dir), false);
  assert.equal(await fs.access(path.join(dir, ".nexus")).then(() => true, () => false), false);
});

test("global (roots) connection from a subfolder of a registered project binds to that project", async (t) => {
  const url = await boot(t);
  const project = await workspace(t);
  const sub = path.join(project, "packages", "app");
  await fs.mkdir(sub, { recursive: true });
  const client = await connect(t, url, { roots: [sub] });
  const res = await call(client);
  assert.doesNotMatch(JSON.stringify(res), /not inside a Nexus project/);
  assert.equal(await auditExists(await fs.realpath(project)), true);
  assert.equal(await auditExists(sub), false);
});

test("http: no explicit workspace binds the single root at the first tool call", async (t) => {
  const url = await boot(t);
  const dir = await workspace(t);
  const client = await connect(t, url, { roots: [dir] });
  const res = await call(client);
  assert.doesNotMatch(JSON.stringify(res), /not inside a Nexus project/);
  assert.equal(await auditExists(dir), true);
});

test("http: no workspace and no roots capability is refused at connect", async (t) => {
  const url = await boot(t);
  const client = new Client({ name: "no-roots", version: "0.0.1" }, { capabilities: {} });
  await assert.rejects(client.connect(new StreamableHTTPClientTransport(new URL(url))));
  await client.close().catch(() => undefined);
});

test("http: several roots are ambiguous and refused without binding", async (t) => {
  const url = await boot(t);
  const a = await workspace(t);
  const b = await workspace(t);
  const client = await connect(t, url, { roots: [a, b] });
  const res = await call(client);
  assert.equal(res.isError, true);
  assert.match(JSON.stringify(res), /more than one workspace/);
  assert.equal(await auditExists(a), false);
  assert.equal(await auditExists(b), false);
});

test("http: an explicit workspace wins and roots are never requested", async (t) => {
  const url = await boot(t);
  const pinned = await workspace(t);
  const other = await workspace(t);
  const state = { roots: [other] };
  const client = await connect(t, `${url}?workspace=${encodeURIComponent(pinned)}`, state);
  await call(client);
  assert.equal(state.calls, 0);
  assert.equal(await auditExists(pinned), true);
  assert.equal(await auditExists(other), false);
});

test("http: a roots change after binding is refused, not followed", async (t) => {
  const url = await boot(t);
  const first = await workspace(t);
  const second = await workspace(t);
  const state = { roots: [first] };
  const client = await connect(t, url, state);
  await call(client);
  state.roots = [second];
  await client.sendRootsListChanged();
  const res = await call(client);
  assert.equal(res.isError, true);
  assert.match(JSON.stringify(res), /changed during this session/);
  assert.equal(await auditExists(second), false);
});

test("http: roots list_changed with the same folder keeps the session working", async (t) => {
  const url = await boot(t);
  const dir = await workspace(t);
  const state = { roots: [dir] };
  const client = await connect(t, url, state);
  await call(client);
  await client.sendRootsListChanged();
  const res = await call(client);
  assert.doesNotMatch(JSON.stringify(res), /changed during this session/);
});
