import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, AppWindow, HardDrive, Radar, RefreshCw, Search, ShieldCheck, Trash2, X } from "lucide-react";
import { ToolView } from "@/components/layout/ToolView";
import { Badge } from "@/components/ui/Badge";
import { Button, IconButton } from "@/components/ui/Button";
import { Card, CardHeader } from "@/components/ui/Card";
import { DataTable, type Column } from "@/components/ui/DataTable";
import { Input } from "@/components/ui/Form";
import { ConfirmDialog } from "@/components/ui/Modal";
import { EmptyState, ErrorNotice, InfoNotice, Progress } from "@/components/ui/Feedback";
import { toast } from "@/components/ui/Toast";
import { uninstaller, util } from "@/lib/api";
import { errorMessage } from "@/lib/ipc";
import { bytes, plural, relative, truncateMiddle } from "@/lib/format";
import type { CleanReport, InstalledApp, ResidueScan } from "@/lib/types";
import { AppIcon } from "./AppIcon";
import { ResiduesCard } from "./ResiduesCard";
import { appMetaLine, tilde } from "./helpers";

export default function AppUninstallerView() {
  const [apps, setApps] = useState<InstalledApp[]>([]);
  const [loadingApps, setLoadingApps] = useState(true);
  const [appsError, setAppsError] = useState<string | null>(null);
  const [lastLoadAt, setLastLoadAt] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [scan, setScan] = useState<ResidueScan | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanError, setScanError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [includeApp, setIncludeApp] = useState(true);
  const [busy, setBusy] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [reports, setReports] = useState<CleanReport[] | null>(null);

  /** Incremental tokens: stale async responses (older app / older reload) are ignored. */
  const scanToken = useRef(0);
  const loadToken = useRef(0);

  const loadApps = useCallback(async () => {
    const token = ++loadToken.current;
    setLoadingApps(true);
    setAppsError(null);
    try {
      const list = await uninstaller.listApps();
      if (loadToken.current !== token) return;
      setApps(list);
      setLastLoadAt(new Date().toISOString());
    } catch (err) {
      if (loadToken.current !== token) return;
      setAppsError(errorMessage(err));
    } finally {
      if (loadToken.current === token) setLoadingApps(false);
    }
  }, []);

  useEffect(() => {
    void loadApps();
  }, [loadApps]);

  const selectApp = useCallback(
    (app: InstalledApp) => {
      if (busy) return;
      setSelectedPath(app.path);
      setScan(null);
      setScanError(null);
      setSelected(new Set());
      setScanning(true);
      // Incremental token: if the user picks another app while this scan runs,
      // its response is discarded instead of overwriting the newer selection.
      const token = ++scanToken.current;
      uninstaller
        .findResidues(app.path)
        .then((result) => {
          if (scanToken.current !== token) return;
          setScan(result);
          // Preselect only high-confidence leftovers the user can actually remove.
          setSelected(
            new Set(result.residues.filter((r) => r.confidence === "high" && !r.needsAdmin).map((r) => r.path)),
          );
        })
        .catch((err: unknown) => {
          if (scanToken.current !== token) return;
          setScanError(errorMessage(err));
        })
        .finally(() => {
          if (scanToken.current !== token) return;
          setScanning(false);
        });
    },
    [busy],
  );

  const clearSelection = useCallback(() => {
    scanToken.current += 1; // invalidate any in-flight residue scan
    setSelectedPath(null);
    setScan(null);
    setScanError(null);
    setScanning(false);
    setSelected(new Set());
  }, []);

  // If a refreshed list no longer contains the selected app (removed elsewhere),
  // drop the selection instead of keeping a residues card with no backing app.
  useEffect(() => {
    if (selectedPath === null || loadingApps) return;
    if (apps.some((a) => a.path === selectedPath)) return;
    clearSelection();
  }, [selectedPath, apps, loadingApps, clearSelection]);

  const filteredApps = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return apps;
    return apps.filter(
      (a) => a.name.toLowerCase().includes(q) || (a.bundleId?.toLowerCase().includes(q) ?? false),
    );
  }, [apps, query]);

  const listedBytes = useMemo(() => filteredApps.reduce((sum, a) => sum + a.sizeBytes, 0), [filteredApps]);
  const selectedApp = useMemo(() => apps.find((a) => a.path === selectedPath) ?? null, [apps, selectedPath]);
  const residues = useMemo(() => scan?.residues ?? [], [scan]);
  const selectedResidues = useMemo(() => residues.filter((r) => selected.has(r.path)), [residues, selected]);

  const selectedBytes = useMemo(
    () =>
      selectedResidues.reduce((sum, r) => sum + r.sizeBytes, 0) +
      (includeApp && selectedApp ? selectedApp.sizeBytes : 0),
    [selectedResidues, includeApp, selectedApp],
  );
  const selectedCount = selectedResidues.length + (includeApp && selectedApp ? 1 : 0);

  const blocked = selectedApp !== null && (selectedApp.protected || selectedApp.running);
  const canTrash = selectedApp !== null && selectedCount > 0 && !blocked && !busy && !scanning;

  const reveal = useCallback(async (path: string) => {
    try {
      await util.reveal(path);
    } catch (err) {
      toast.error("Could not open Finder", errorMessage(err));
    }
  }, []);

  const runUninstall = useCallback(async () => {
    const app = selectedApp;
    if (!app || busy) return;
    setBusy(true);
    try {
      const result = await uninstaller.uninstall(app.path, [...selected], includeApp);
      const freed = result.reduce((sum, r) => sum + r.freedBytes, 0);
      const failed = result.filter((r) => !r.ok);
      setConfirmOpen(false);
      setReports(result);
      if (failed.length === 0) {
        toast.success(
          `${bytes(freed)} moved to the Trash`,
          `${app.name} · ${plural(result.length, "item")} recoverable from Finder`,
        );
      } else {
        toast.error(
          `${failed.length} of ${result.length} items failed`,
          failed[0]?.error ?? "Some paths could not be moved to the Trash.",
        );
      }
      clearSelection();
      await loadApps();
    } catch (err) {
      toast.error("Uninstall failed", errorMessage(err));
    } finally {
      setBusy(false);
      setConfirmOpen(false);
    }
  }, [selectedApp, busy, selected, includeApp, clearSelection, loadApps]);

  const maxAppBytes = useMemo(() => apps.reduce((max, a) => Math.max(max, a.sizeBytes), 0), [apps]);

  const appColumns: Column<InstalledApp>[] = [
    {
      key: "name",
      header: "App",
      sortable: true,
      sortValue: (a) => a.name.toLowerCase(),
      render: (a) => (
        <div className="flex items-center gap-2.5 min-w-0 py-1">
          <AppIcon appPath={a.path} size={26} />
          <div className="min-w-0 leading-tight">
            <div className="flex items-center gap-1.5">
              <span className="text-[12px] font-medium text-on-surface truncate max-w-[190px]">{a.name}</span>
              {a.mas && (
                <Badge tone="tertiary" className="h-4" title="Installed from the Mac App Store">
                  MAS
                </Badge>
              )}
              {a.running && (
                <Badge tone="warning" className="h-4" title="Currently running — quit it before uninstalling">
                  running
                </Badge>
              )}
              {a.protected && (
                <Badge tone="neutral" className="h-4" title={a.protectedReason ?? "Protected app"}>
                  protected
                </Badge>
              )}
            </div>
            <div className="font-mono text-[9.5px] text-outline/80 truncate max-w-[240px]">{appMetaLine(a)}</div>
          </div>
        </div>
      ),
    },
    {
      key: "sizeBytes",
      header: "Size",
      align: "right",
      mono: true,
      width: 92,
      sortable: true,
      sortValue: (a) => a.sizeBytes,
      render: (a) => (
        <div className="flex flex-col items-end gap-1">
          <span className="text-on-surface">{bytes(a.sizeBytes)}</span>
          <div className="h-[3px] w-20 overflow-hidden rounded-full bg-white/[0.06]" aria-hidden>
            <div
              className="h-full rounded-full bg-primary/70"
              style={{ width: `${maxAppBytes > 0 ? Math.max(2, (a.sizeBytes / maxAppBytes) * 100) : 0}%` }}
            />
          </div>
        </div>
      ),
    },
  ];

  const confirmEntries = useMemo(() => {
    if (!selectedApp) return [] as { key: string; label: string; detail: string; size: number }[];
    const entries = selectedResidues.map((r) => ({
      key: r.path,
      label: r.kind.replace(/-/g, " "),
      detail: tilde(r.path),
      size: r.sizeBytes,
    }));
    if (includeApp) {
      entries.unshift({
        key: selectedApp.path,
        label: `${selectedApp.name} (app bundle)`,
        detail: tilde(selectedApp.path),
        size: selectedApp.sizeBytes,
      });
    }
    return entries;
  }, [selectedApp, selectedResidues, includeApp]);

  const confirmMessage = useMemo(() => {
    if (!selectedApp) return "";
    const recoverable = "Nothing is erased on the spot: items sit in the Trash and can be restored from Finder.";
    if (includeApp) {
      return selectedResidues.length > 0
        ? `Moves ${selectedApp.name} plus ${plural(selectedResidues.length, "leftover")} — ${plural(selectedCount, "item")}, about ${bytes(selectedBytes)} — to the Trash. ${recoverable}`
        : `Moves ${selectedApp.name} — about ${bytes(selectedBytes)} — to the Trash. ${recoverable}`;
    }
    return `Moves ${plural(selectedResidues.length, "leftover")} — about ${bytes(selectedBytes)} — to the Trash; the app itself stays in place. ${recoverable}`;
  }, [selectedApp, includeApp, selectedResidues.length, selectedCount, selectedBytes]);

  const okCount = reports?.filter((r) => r.ok).length ?? 0;
  const freedTotal = reports?.reduce((sum, r) => sum + r.freedBytes, 0) ?? 0;

  return (
    <>
      <ToolView
        eyebrow="DEEP UNINSTALL"
        eyebrowTone="primary"
        eyebrowHint="BUNDLE + LEFTOVERS · TRASH-FIRST"
        title="App Uninstaller"
        description="Pick an installed app, review the preferences, caches, containers and logs it may still own, then move the bundle and its leftovers to the Trash in one pass."
        telemetry={[
          { label: "Apps", value: String(filteredApps.length), tone: "neutral", icon: <AppWindow size={14} /> },
          { label: "Listed size", value: bytes(listedBytes), tone: "tertiary", icon: <HardDrive size={14} /> },
          {
            label: "Residues",
            value: scanning ? "…" : selectedApp ? String(residues.length) : "—",
            tone: !scanning && residues.length > 0 ? "warning" : "neutral",
            icon: <Radar size={14} />,
          },
        ]}
        toolbar={
          <>
            <div className="w-44">
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Filter name or bundle id…"
                aria-label="Filter installed apps"
                sizeVariant="sm"
                leading={<Search size={11} />}
              />
            </div>
            <Button
              icon={<RefreshCw size={13} />}
              onClick={() => void loadApps()}
              loading={loadingApps}
              disabled={loadingApps || busy}
            >
              Refresh
            </Button>
            <Button variant="destructive" icon={<Trash2 size={13} />} onClick={() => setConfirmOpen(true)} disabled={!canTrash}>
              Move to Trash{selectedCount > 0 ? ` (${bytes(selectedBytes)})` : ""}
            </Button>
          </>
        }
        status={
          busy ? (
            <Badge tone="warning" dot pulse>
              Moving to Trash…
            </Badge>
          ) : loadingApps ? (
            <Badge tone="primary" dot pulse>
              listing apps…
            </Badge>
          ) : scanning ? (
            <Badge tone="primary" dot pulse>
              scanning residues…
            </Badge>
          ) : (
            <Badge tone={apps.length > 0 ? "success" : "neutral"} dot>
              {`${query.trim() ? `${filteredApps.length}/${apps.length} apps` : plural(apps.length, "app")}${lastLoadAt ? ` · ${relative(lastLoadAt)}` : ""}`}
            </Badge>
          )
        }
      >
        {appsError && <ErrorNotice title="Could not list installed apps" message={appsError} onRetry={() => void loadApps()} />}

        <InfoNotice tone="neutral" icon={<Trash2 size={12} />}>
          Trash-first uninstall: the bundle and every checked leftover move to the <span className="font-medium">Trash</span>,
          so nothing is lost until Finder empties it. Admin-owned leftovers are listed for reference but skipped in this version.
        </InfoNotice>

        <Card className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <CardHeader
            title="Installed apps"
            hint={`${plural(filteredApps.length, "app")} · click a row to find leftovers`}
            icon={<AppWindow size={13} />}
            actions={
              <Badge tone="neutral" mono>
                {bytes(listedBytes)} listed
              </Badge>
            }
          />
          {loadingApps && <Progress indeterminate label="Listing installed apps" height={2} />}
          <div className="min-h-0 flex-1 overflow-auto">
            <DataTable
              ariaLabel="Installed applications"
              columns={appColumns}
              rows={filteredApps}
              rowKey={(a) => a.path}
              onRowClick={selectApp}
              activeKey={selectedPath}
              initialSort={{ key: "sizeBytes", dir: "desc" }}
              empty={
                <EmptyState
                  compact
                  icon={
                    loadingApps ? (
                      <RefreshCw size={16} className="animate-spin" />
                    ) : appsError ? (
                      <AlertTriangle size={16} className="text-error" />
                    ) : (
                      <AppWindow size={16} />
                    )
                  }
                  title={
                    loadingApps
                      ? "Listing installed apps…"
                      : appsError
                        ? "Could not list apps"
                        : query.trim()
                          ? "No apps match"
                          : "No apps found"
                  }
                  description={
                    loadingApps
                      ? "Reading /Applications and ~/Applications — measuring bundles takes a moment."
                      : appsError
                        ? "The backend rejected the request. Retry to load the list again."
                        : query.trim()
                          ? "Nothing matches the current filter. Clear the search to see every app."
                          : "No .app bundles were found in the scanned locations."
                  }
                  action={
                    appsError && !loadingApps ? (
                      <Button size="xs" icon={<RefreshCw size={11} />} onClick={() => void loadApps()}>
                        Retry
                      </Button>
                    ) : query.trim() && !loadingApps ? (
                      <Button size="xs" onClick={() => setQuery("")}>
                        Clear filter
                      </Button>
                    ) : undefined
                  }
                />
              }
            />
          </div>
        </Card>

        {selectedApp && (
          <ResiduesCard
            app={selectedApp}
            scan={scan}
            scanning={scanning}
            error={scanError}
            selected={selected}
            onSelectedChange={setSelected}
            includeApp={includeApp}
            onIncludeAppChange={setIncludeApp}
            selectedCount={selectedCount}
            selectedBytes={selectedBytes}
            onReveal={(path) => void reveal(path)}
            onRetryScan={() => selectApp(selectedApp)}
            onClear={clearSelection}
            canUninstall={canTrash}
            onUninstall={() => setConfirmOpen(true)}
          />
        )}

        {reports && (
          <Card className="shrink-0 overflow-hidden">
            <CardHeader
              title="Trash report"
              hint={`${okCount}/${reports.length} moved · ${bytes(freedTotal)} recoverable`}
              icon={<ShieldCheck size={13} />}
              actions={
                <IconButton label="Dismiss trash report" icon={<X size={12} />} size="sm" onClick={() => setReports(null)} />
              }
            />
            <div className="max-h-40 overflow-y-auto divide-y divide-white/[0.05]">
              {reports.map((report) => (
                <div key={report.id} className="flex items-center gap-2 px-3 py-1.5 text-[11.5px]">
                  <Badge tone={report.ok ? "success" : "error"} dot>
                    {report.ok ? "ok" : "failed"}
                  </Badge>
                  <span className="text-on-surface truncate max-w-[260px]" title={report.label}>
                    {report.label}
                  </span>
                  {report.error && (
                    <span className="font-mono text-[10px] text-outline truncate min-w-0" title={report.error}>
                      {report.error}
                    </span>
                  )}
                  <span
                    className={`ml-auto font-mono text-[11px] tnum shrink-0 ${report.freedBytes > 0 ? "text-secondary" : "text-outline"}`}
                  >
                    {bytes(report.freedBytes)}
                  </span>
                </div>
              ))}
            </div>
          </Card>
        )}
      </ToolView>

      {selectedApp && (
        <ConfirmDialog
          open={confirmOpen}
          busy={busy}
          destructive
          title={`Are you sure you want to uninstall ${selectedApp.name}?`}
          message={confirmMessage}
          confirmLabel={`Yes, move ${bytes(selectedBytes)} to Trash`}
          cancelLabel="No, keep everything"
          onConfirm={() => void runUninstall()}
          onCancel={() => {
            if (!busy) setConfirmOpen(false);
          }}
          detail={
            <div className="max-h-48 overflow-y-auto rounded-lg border border-white/[0.07] bg-black/35 divide-y divide-white/[0.05]">
              {confirmEntries.slice(0, 20).map((entry) => (
                <div key={entry.key} className="flex items-center justify-between gap-2 px-2 py-1.5 text-[11px]">
                  <span className="text-on-surface truncate">{entry.label}</span>
                  <span className="font-mono text-[10px] text-outline/90 truncate min-w-0" title={entry.detail}>
                    {truncateMiddle(entry.detail, 40)}
                  </span>
                  <span className="font-mono text-[10px] text-on-variant shrink-0">{bytes(entry.size)}</span>
                </div>
              ))}
              {confirmEntries.length > 20 && (
                <div className="px-2 py-1.5 text-[10.5px] text-outline">+ {confirmEntries.length - 20} more</div>
              )}
            </div>
          }
        />
      )}
    </>
  );
}
