import type { Session } from "../lib/types";
import { fmtAgo, fmtGbFromMb } from "../lib/format";
import { Badge, Button, Menu } from "./ui";

export type CardAction =
  | "start"
  | "reconnect"
  | "toggleNet"
  | "pause"
  | "resume"
  | "stop"
  | "inject"
  | "edit"
  | "reset"
  | "delete";

/** Grille commune à l'en-tête et aux lignes. */
export const ROW_GRID = "grid grid-cols-[minmax(180px,2fr)_minmax(130px,1.2fr)_100px_110px_240px] items-center gap-4";

const STATUS = {
  running: { text: "en cours", dot: "bg-ok" },
  paused: { text: "en pause", dot: "bg-warn" },
  stopped: { text: "arrêtée", dot: "bg-faint" },
} as const;

function NetBadge({ s }: { s: Session }) {
  if (s.network_mode === "offline") return <Badge tone="ok" dot>Hors ligne</Badge>;
  if (!s.link_up) return <Badge tone="muted" dot>Internet coupé</Badge>;
  if (s.network_mode === "lan_approved") return <Badge tone="bad" dot>Réseau local</Badge>;
  return <Badge tone="warn" dot>Internet seul</Badge>;
}

export function SessionRow({
  s,
  baseLabel,
  busy,
  onAction,
}: {
  s: Session;
  baseLabel: string;
  busy: boolean;
  onAction: (a: CardAction) => void;
}) {
  const active = s.status !== "stopped";
  const hasNic = s.network_mode !== "offline";
  const status = STATUS[s.status];

  return (
    <div className={`${ROW_GRID} min-h-16 rounded-xl border border-line bg-panel px-4 py-2.5`}>
      <div className="flex min-w-0 items-center gap-3">
        <span className={`h-2.5 w-2.5 flex-none rounded-full ${status.dot}`} aria-hidden="true" />
        <div className="min-w-0">
          <div className="truncate font-semibold" title={s.name}>
            {s.name}
          </div>
          <div className="mt-0.5 truncate text-[12.5px] text-muted">
            {baseLabel} · {status.text}
            {s.injected_iso ? " · fichiers injectés" : ""}
          </div>
        </div>
      </div>
      <div>
        <NetBadge s={s} />
      </div>
      <div className="font-mono text-[12.5px] text-fg2">
        {fmtGbFromMb(s.ram_mb)} · {s.vcpu} vCPU
      </div>
      <div className="text-[13px] text-fg2">{fmtAgo(s.last_opened_at)}</div>
      <div className="flex items-center justify-end gap-2">
        {active && hasNic && (
          <Button size="sm" variant={s.link_up ? "danger-outline" : "plain"} disabled={busy} onClick={() => onAction("toggleNet")}>
            {s.link_up ? "Couper" : "Rétablir"}
          </Button>
        )}
        {s.status === "running" && (
          <Button size="sm" variant="primary" disabled={busy} onClick={() => onAction("reconnect")}>
            Ouvrir
          </Button>
        )}
        {s.status === "paused" && (
          <Button size="sm" variant="primary" disabled={busy} onClick={() => onAction("resume")}>
            Reprendre
          </Button>
        )}
        {!active && (
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => onAction("start")}>
            Démarrer
          </Button>
        )}
        <Menu
          label={`Plus d'actions pour ${s.name}`}
          items={[
            s.status === "running" && { label: "Mettre en pause", onSelect: () => onAction("pause") },
            s.status === "paused" && { label: "Ouvrir l'écran", onSelect: () => onAction("reconnect") },
            active && { label: "Injecter un fichier…", onSelect: () => onAction("inject") },
            active && { label: "Arrêter…", onSelect: () => onAction("stop") },
            !active && { label: "Modifier la configuration…", onSelect: () => onAction("edit") },
            !active &&
              hasNic && {
                label: s.link_up ? "Démarrer avec Internet coupé" : "Démarrer avec Internet connecté",
                onSelect: () => onAction("toggleNet"),
              },
            !active && { label: "Réinitialiser depuis l'image…", onSelect: () => onAction("reset") },
            { label: "Supprimer définitivement…", onSelect: () => onAction("delete"), danger: true, disabled: busy },
          ]}
        />
      </div>
    </div>
  );
}
