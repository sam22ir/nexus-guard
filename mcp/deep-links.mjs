// The `nexus://` links the desktop app registers. Refusals that tell an agent
// "this service is not linked" or "the login is missing" end with one of these,
// so the developer can click straight to the right place in Nexus Guard.
// Links carry only the project id and the provider name, never a credential.
export const DEEP_LINK_SCHEME = "nexus";

const PROJECT_ID = /^[a-zA-Z0-9_-]{1,128}$/;
const PROVIDER = /^[a-z0-9][a-z0-9-]{0,39}$/;

/** The link that opens one project's binding modal for one provider, or null when either id is unsafe. */
export function projectLinkUrl(projectId, provider) {
  if (typeof projectId !== "string" || !PROJECT_ID.test(projectId)) return null;
  const slug = typeof provider === "string" ? provider.trim().toLowerCase() : "";
  if (!PROVIDER.test(slug)) return null;
  return `${DEEP_LINK_SCHEME}://project/${projectId}/link/${slug}`;
}

export function accountsLinkUrl() {
  return `${DEEP_LINK_SCHEME}://accounts`;
}

/**
 * Parses a deep link the app received. Strict: scheme, host, path shape and
 * characters are all checked; credentials, ports, queries and fragments refuse.
 * Returns null for anything else.
 */
export function parseDeepLink(raw) {
  if (typeof raw !== "string" || raw.length > 512) return null;
  let url;
  try {
    url = new URL(raw);
  } catch {
    return null;
  }
  if (url.protocol !== `${DEEP_LINK_SCHEME}:`) return null;
  if (url.username || url.password || url.port || url.search || url.hash) return null;
  if (url.host === "accounts" && (url.pathname === "" || url.pathname === "/")) return { kind: "accounts" };
  if (url.host !== "project") return null;
  const parts = url.pathname.split("/");
  // "/<id>/link/<provider>" splits to ["", id, "link", provider].
  if (parts.length !== 4 || parts[0] !== "" || parts[2] !== "link") return null;
  const [, projectId, , provider] = parts;
  if (!PROJECT_ID.test(projectId) || !PROVIDER.test(provider)) return null;
  return { kind: "project-link", projectId, provider };
}

/** Text appended to a "not linked" refusal. Empty when no safe link can be made. */
export function notLinkedHint(projectId, provider) {
  const link = projectLinkUrl(projectId, provider);
  return link ? ` To link it, open ${link} in Nexus Guard, then retry.` : "";
}

/** Text appended to a "login missing" refusal. */
export function loginMissingHint() {
  return ` To sign in, open ${accountsLinkUrl()} in Nexus Guard, then retry.`;
}
