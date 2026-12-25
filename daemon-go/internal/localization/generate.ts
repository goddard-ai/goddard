// Generate the daemon's English catalog from the shared Rust catalog.
// Run with: go generate ./internal/localization
import { createHash } from "node:crypto";

const source = Bun.file("../../../locales/app.yml");
const bytes = await source.arrayBuffer();
const parsed = Bun.YAML.parse(new TextDecoder().decode(bytes)) as Record<string, unknown>;
const entries: Record<string, string> = {};
for (const [key, value] of Object.entries(parsed)) {
  if (key === "_version") continue;
  if (!value || typeof value !== "object" || typeof (value as { en?: unknown }).en !== "string") {
    throw new Error(`Missing English translation for ${key}`);
  }
  entries[key] = (value as { en: string }).en;
}
const sourceSHA256 = createHash("sha256").update(new Uint8Array(bytes)).digest("hex");
await Bun.write("catalog.json", JSON.stringify({ sourceSHA256, entries }) + "\n");
