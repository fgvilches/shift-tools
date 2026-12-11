import type { Tone } from "@/components/ui/Badge";
import { truncateMiddle } from "@/lib/format";
import type { InstalledApp } from "@/lib/types";

/** Abbreviates the home prefix, e.g. /Users/shift/Library/… → ~/Library/…. */
export function tilde(path: string): string {
  return path.replace(/^\/Users\/[^/]+/, "~");
}

/** Second line under an app name: version · bundle id (falls back to the path). */
export function appMetaLine(app: InstalledApp): string {
  const parts = [app.version, app.bundleId].filter((part): part is string => part !== null && part !== "");
  if (parts.length > 0) return parts.join(" · ");
  return truncateMiddle(tilde(app.path), 44);
}

/**
 * Colors for the residue kinds emitted by the Rust core
 * (preferences, app-support, caches, logs, container, group-container,
 * saved-state, launch-agent, webkit, http-storage, cookies, other).
 * Unknown kinds fall back to neutral.
 */
export const RESIDUE_KIND_TONE: Record<string, Tone> = {
  preferences: "primary",
  "app-support": "tertiary",
  caches: "success",
  logs: "warning",
  container: "tertiary",
  "group-container": "tertiary",
  "saved-state": "primary",
  "launch-agent": "warning",
  webkit: "tertiary",
  "http-storage": "success",
  cookies: "success",
  other: "neutral",
};
