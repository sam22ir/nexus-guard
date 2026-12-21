// A folder is a Nexus project when it carries `.nexus/project.json` with a
// project name (the file the app writes at registration). A global, roots-bound
// connection may only bind to such a folder or to a subfolder of one.
import fs from "node:fs/promises";
import path from "node:path";

export async function isRegisteredProjectFolder(dir) {
  try {
    const manifest = JSON.parse(await fs.readFile(path.join(dir, ".nexus", "project.json"), "utf8"));
    return Boolean(manifest) && typeof manifest === "object" && typeof manifest.project === "string" && manifest.project.trim() !== "";
  } catch {
    return false;
  }
}

/** Nearest registered project at or above `start`, or null. Never guesses sideways. */
export async function findRegisteredProject(start) {
  let dir = await fs.realpath(start).catch(() => path.resolve(start));
  for (;;) {
    if (await isRegisteredProjectFolder(dir)) return dir;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}
