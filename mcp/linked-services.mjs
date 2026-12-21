// What an agent may learn about the services linked to its project: which
// services are linked, what each binding covers, and whether the developer has
// allowed changes. Identity and limits only. Never a token, key or login value.
import { readBindingScope } from "./binding-scopes.mjs";
import { serviceScopeSpec } from "./providers.mjs";
import { readWriteGrant } from "./write-grants.mjs";

/**
 * One entry per configured connection of a ready project context.
 * `readGrant` and `readScope` are injectable so tests never touch the real config folder.
 */
export async function summarizeLinkedServices(context, { readGrant = readWriteGrant, readScope = readBindingScope } = {}) {
  if (!context || context.status !== "ready" || !Array.isArray(context.connections)) return [];
  const out = [];
  for (const connection of context.connections) {
    const provider = String(connection.provider ?? "").toLowerCase();
    const linked = connection.status === "connected";
    const spec = serviceScopeSpec(provider);
    const scopeValue = linked ? await readScope(context.project_id, connection.connection_id) : null;
    const writesAllowed = linked ? await readGrant(context.project_id, connection.connection_id) : false;
    out.push({
      provider,
      linked,
      environment: connection.environment ?? context.environment ?? "development",
      limits: {
        // A binding covers the whole signed-in account unless the developer narrowed it.
        scope: { label: spec ? spec.label : "account", value: scopeValue ?? null, narrowed: scopeValue != null },
        writes: writesAllowed ? "allowed by the developer" : "read-only unless the developer allows changes",
      },
    });
  }
  return out;
}
