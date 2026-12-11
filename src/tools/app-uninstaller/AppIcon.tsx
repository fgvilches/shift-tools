import { useEffect, useState } from "react";
import { AppWindow } from "lucide-react";
import { uninstaller } from "@/lib/api";

/**
 * Real app icons, fetched lazily from the backend (`app_icon` → PNG data URL).
 * Results are cached per path for the whole session, and at most MAX_PARALLEL
 * `sips` conversions run at once so a long list never spawns dozens of processes.
 */
const MAX_PARALLEL = 4;
const cache = new Map<string, string | null>();
const inflight = new Map<string, Promise<string | null>>();
const waiting: Array<() => void> = [];
let running = 0;

function schedule<T>(task: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      running += 1;
      task()
        .then(resolve, reject)
        .finally(() => {
          running -= 1;
          waiting.shift()?.();
        });
    };
    if (running < MAX_PARALLEL) start();
    else waiting.push(start);
  });
}

export function loadAppIcon(appPath: string): Promise<string | null> {
  if (cache.has(appPath)) return Promise.resolve(cache.get(appPath) ?? null);
  let pending = inflight.get(appPath);
  if (!pending) {
    pending = schedule(() => uninstaller.appIcon(appPath))
      .catch(() => null)
      .then((url) => {
        cache.set(appPath, url);
        return url;
      })
      .finally(() => inflight.delete(appPath));
    inflight.set(appPath, pending);
  }
  return pending;
}

export function AppIcon({ appPath, size = 24 }: { appPath: string; size?: number }) {
  const [src, setSrc] = useState<string | null>(() => cache.get(appPath) ?? null);

  useEffect(() => {
    let alive = true;
    void loadAppIcon(appPath).then((url) => {
      if (alive) setSrc(url);
    });
    return () => {
      alive = false;
    };
  }, [appPath]);

  if (src) {
    return (
      <img
        src={src}
        alt=""
        width={size}
        height={size}
        draggable={false}
        className="shrink-0 rounded-[22%] shadow-[0_1px_2px_rgba(0,0,0,0.35)]"
      />
    );
  }
  return (
    <span
      aria-hidden
      style={{ width: size, height: size }}
      className="flex shrink-0 items-center justify-center rounded-[22%] border border-white/[0.06] bg-white/[0.05] text-on-variant"
    >
      <AppWindow size={Math.round(size * 0.45)} />
    </span>
  );
}
