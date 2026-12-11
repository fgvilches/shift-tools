import { useMemo } from "react";
import { Activity, FolderOpen, Info, Lock, Radar, RefreshCw, Trash2, X } from "lucide-react";
import { Badge } from "@/components/ui/Badge";
import { Button, IconButton } from "@/components/ui/Button";
import { Card, CardHeader } from "@/components/ui/Card";
import { Checkbox } from "@/components/ui/Form";
import { DataTable, type Column } from "@/components/ui/DataTable";
import { EmptyState, ErrorNotice, InfoNotice, Progress } from "@/components/ui/Feedback";
import { bytes, plural, truncateMiddle } from "@/lib/format";
import type { InstalledApp, Residue, ResidueScan } from "@/lib/types";
import { RESIDUE_KIND_TONE, tilde } from "./helpers";

export interface ResiduesCardProps {
  app: InstalledApp;
  scan: ResidueScan | null;
  scanning: boolean;
  error: string | null;
  selected: Set<string>;
  onSelectedChange: (next: Set<string>) => void;
  includeApp: boolean;
  onIncludeAppChange: (checked: boolean) => void;
  /** Checked residues + the app bundle itself when `includeApp` is on. */
  selectedCount: number;
  selectedBytes: number;
  onReveal: (path: string) => void;
  onRetryScan: () => void;
  onClear: () => void;
  /** Whether the uninstall action is currently allowed (not busy, not protected, not running). */
  canUninstall: boolean;
  /** Opens the confirmation dialog; the dialog itself performs the Trash move. */
  onUninstall: () => void;
}

/**
 * Second card of the App Uninstaller: leftovers found for the selected app,
 * with per-row checkboxes (high confidence preselected, admin rows locked),
 * the "move the app too" switch, and the running selection counter.
 */
export function ResiduesCard({
  app,
  scan,
  scanning,
  error,
  selected,
  onSelectedChange,
  includeApp,
  onIncludeAppChange,
  selectedCount,
  selectedBytes,
  onReveal,
  onRetryScan,
  onClear,
  canUninstall,
  onUninstall,
}: ResiduesCardProps) {
  const residues = scan?.residues ?? [];
  const residueBytes = useMemo(() => residues.reduce((sum, r) => sum + r.sizeBytes, 0), [residues]);
  const highConfidencePaths = useMemo(
    () => new Set(residues.filter((r) => r.confidence === "high" && !r.needsAdmin).map((r) => r.path)),
    [residues],
  );
  const hasMedium = useMemo(() => residues.some((r) => r.confidence === "medium"), [residues]);

  const toggleResidue = (residue: Residue) => {
    // v1 never removes paths that need elevated privileges.
    if (residue.needsAdmin) return;
    const next = new Set(selected);
    if (next.has(residue.path)) next.delete(residue.path);
    else next.add(residue.path);
    onSelectedChange(next);
  };

  const columns: Column<Residue>[] = [
    {
      key: "select",
      header: "",
      width: 36,
      render: (r) => (
        <Checkbox
          checked={selected.has(r.path)}
          disabled={r.needsAdmin}
          onChange={() => toggleResidue(r)}
          className="justify-center"
          label={
            <span className="sr-only">
              {r.needsAdmin
                ? `Needs admin, cannot be selected: ${truncateMiddle(tilde(r.path), 40)}`
                : `Select ${truncateMiddle(tilde(r.path), 40)}`}
            </span>
          }
        />
      ),
    },
    {
      key: "path",
      header: "Path",
      sortable: true,
      sortValue: (r) => r.path,
      render: (r) => (
        <span className="block max-w-[340px] truncate font-mono text-[10.5px] text-on-surface" title={r.path}>
          {truncateMiddle(tilde(r.path), 52)}
        </span>
      ),
    },
    {
      key: "kind",
      header: "Kind",
      width: 110,
      sortable: true,
      sortValue: (r) => r.kind,
      render: (r) => (
        <Badge tone={RESIDUE_KIND_TONE[r.kind] ?? "neutral"} mono>
          {r.kind.replace(/-/g, " ")}
        </Badge>
      ),
    },
    {
      key: "confidence",
      header: "Confidence",
      width: 118,
      sortable: true,
      sortValue: (r) => r.confidence,
      render: (r) => (
        <span className="inline-flex items-center gap-1">
          <Badge tone={r.confidence === "high" ? "success" : "warning"} title={r.reason}>
            {r.confidence}
          </Badge>
          {r.needsAdmin && (
            <Badge
              tone="neutral"
              className="h-4"
              title="Requires administrator privileges — this version leaves it untouched"
            >
              admin
            </Badge>
          )}
        </span>
      ),
    },
    {
      key: "sizeBytes",
      header: "Size",
      align: "right",
      mono: true,
      width: 84,
      sortable: true,
      sortValue: (r) => r.sizeBytes,
      render: (r) => <span className="text-on-surface">{bytes(r.sizeBytes)}</span>,
    },
    {
      key: "actions",
      header: "",
      width: 44,
      align: "right",
      render: (r) => (
        <IconButton
          size="sm"
          label={`Reveal ${truncateMiddle(tilde(r.path), 28)} in Finder`}
          icon={<FolderOpen size={11} />}
          onClick={() => onReveal(r.path)}
        />
      ),
    },
  ];

  return (
    <Card className="flex shrink-0 flex-col overflow-hidden" aria-label={`Leftovers panel for ${app.name}`}>
      <CardHeader
        title={`Residues · ${app.name}`}
        hint={
          scanning ? "Scanning typical leftover locations…" : `${plural(residues.length, "item")} · ${bytes(residueBytes)} found`
        }
        icon={<Radar size={13} />}
        actions={
          <>
            <Badge tone={selectedCount > 0 ? "primary" : "neutral"} mono>
              {`${plural(selectedCount, "item")} · ${bytes(selectedBytes)} selected`}
            </Badge>
            <IconButton label="Clear selected app" icon={<X size={12} />} size="sm" onClick={onClear} />
          </>
        }
      />
      {scanning && <Progress indeterminate label={`Scanning ${app.name} for leftovers`} height={2} />}

      {(app.protected || app.running || hasMedium) && (
        <div className="flex flex-col gap-1.5 px-3 pt-2.5">
          {app.protected && (
            <InfoNotice tone="warning" icon={<Lock size={12} />}>
              <span className="font-medium">{app.protectedReason ?? "This app is protected."}</span> Move to Trash stays
              disabled for protected apps.
            </InfoNotice>
          )}
          {app.running && (
            <InfoNotice tone="warning" icon={<Activity size={12} />}>
              <span className="font-medium">{app.name}</span> is running. Quit it first.
            </InfoNotice>
          )}
          {hasMedium && (
            <InfoNotice tone="neutral" icon={<Info size={12} />}>
              Medium confidence: may belong to a different app — review before selecting.
            </InfoNotice>
          )}
        </div>
      )}

      {error && (
        <div className="px-3 pt-2.5">
          <ErrorNotice title="Residue scan failed" message={error} onRetry={onRetryScan} />
        </div>
      )}

      <div className="max-h-[38vh] overflow-y-auto">
        <DataTable
          ariaLabel={`Leftovers found for ${app.name}`}
          columns={columns}
          rows={residues}
          rowKey={(r) => r.path}
          empty={
            <EmptyState
              compact
              icon={scanning ? <Radar size={16} className="animate-pulse" /> : <Radar size={16} />}
              title={scanning ? "Scanning for leftovers…" : error ? "Scan failed" : "No leftovers found"}
              description={
                scanning
                  ? `Checking preferences, caches, containers and logs that ${app.name} may own.`
                  : error
                    ? "The backend rejected the request. Retry to scan again."
                    : `${app.name} looks clean beyond the app bundle itself.`
              }
              action={
                !scanning && error ? (
                  <Button size="xs" icon={<RefreshCw size={11} />} onClick={onRetryScan}>
                    Retry scan
                  </Button>
                ) : undefined
              }
            />
          }
        />
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-white/[0.055] px-3.5 py-2">
        <Checkbox
          checked={includeApp}
          onChange={onIncludeAppChange}
          label={
            <span className="text-[11.5px]">
              Also move <span className="inline-block max-w-[240px] truncate align-bottom font-medium text-on-surface">{app.name}</span> itself to the Trash
            </span>
          }
        />
        <div className="flex items-center gap-1.5">
          <Button
            size="xs"
            onClick={() => onSelectedChange(new Set(highConfidencePaths))}
            disabled={highConfidencePaths.size === 0}
          >
            Select high-confidence
          </Button>
          <Button size="xs" variant="ghost" onClick={() => onSelectedChange(new Set())} disabled={selected.size === 0}>
            Select none
          </Button>
          <Button size="xs" variant="destructive" icon={<Trash2 size={11} />} onClick={onUninstall} disabled={!canUninstall}>
            Uninstall {app.name}…
          </Button>
        </div>
      </div>
    </Card>
  );
}
