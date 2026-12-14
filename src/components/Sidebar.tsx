import type { ReactNode } from "react";
import type { HostInfo, RamBudget } from "../lib/types";
import { fmtBytes, fmtGbFromMb } from "../lib/format";
import { Icon } from "./ui";

export type Page = "sessions" | "images" | "settings";

export function Sidebar({
  page,
  setPage,
  host,
  budget,
  consoles,
  openConsoles,
  consoleActive,
  sessionsCount,
  preparing,
  canCut,
  onCutAll,
  onRefreshHost,
  rail,
}: {
  page: Page;
  setPage: (p: Page) => void;
  host: HostInfo;
  budget: RamBudget | null;
  consoles: number;
  openConsoles: () => void;
  /** L'onglet Consoles est affiché. */
  consoleActive: boolean;
  sessionsCount: number;
  /** Une image de base est en préparation. */
  preparing: boolean;
  canCut: boolean;
  onCutAll: () => void;
  onRefreshHost: () => void;
  /** Barre réduite à des icônes (console, fenêtre étroite). */
  rail: boolean;
}) {
  const used = budget ? budget.allocated_mb / Math.max(1, budget.total_mb) : 0;
  const qemuText = !host.checked ? "…" : host.qemu_path ? `${host.qemu_version ?? "?"}${host.qemu_bundled ? " · fourni" : ""}` : "absent";
  const accelOk = host.accel !== "tcg";

  const item = (key: string, label: string, icon: string, active: boolean, onClick: () => void, extra?: ReactNode) => (
    <button
      key={key}
      type="button"
      onClick={onClick}
      aria-current={active ? "page" : undefined}
      aria-label={rail ? label : undefined}
      title={rail ? label : undefined}
      className={`relative flex min-h-10 flex-none items-center gap-2.5 rounded-[10px] ${rail ? "w-11 justify-center" : "px-3"} ${
        active ? "bg-sel font-semibold text-fg" : "text-fg2 hover:bg-raise"
      }`}
    >
      <Icon name={icon} />
      {!rail && label}
      {extra}
    </button>
  );

  const count = (n: number, strong = false) =>
    rail ? (
      n > 0 && strong ? <span className="absolute top-1 right-1 h-2 w-2 rounded-full bg-blue" /> : null
    ) : (
      <span
        className={`ml-auto flex h-5 min-w-5 items-center justify-center rounded-full px-1.5 text-xs ${
          strong ? "bg-blue font-semibold text-white" : "font-medium text-muted"
        }`}
      >
        {n}
      </span>
    );
  const dot = preparing ? (
    <span className={`${rail ? "absolute top-1.5 right-1.5" : "ml-auto"} h-2 w-2 rounded-full bg-warn`} title="Préparation en cours" />
  ) : null;

  return (
    <nav
      aria-label="Navigation principale"
      className={`flex h-full flex-none flex-col gap-1 overflow-y-auto border-r border-line bg-side py-5 ${rail ? "w-16 items-center px-0" : "w-60 px-3.5"}`}
    >
      <div className={`flex items-center gap-2.5 ${rail ? "pb-4" : "px-2 pb-5"}`}>
        <div className="flex h-[34px] w-[34px] items-center justify-center rounded-[10px] bg-ok-bg text-ok">
          <Icon name="shield" size={18} />
        </div>
        {!rail && (
          <div>
            <div className="text-base font-bold">Phénix</div>
            <div className="text-xs text-muted">Sessions isolées</div>
          </div>
        )}
      </div>

      {item("sessions", "Sessions", "monitor", !consoleActive && page === "sessions", () => setPage("sessions"), count(sessionsCount))}
      {item("images", "Images de base", "disk", !consoleActive && page === "images", () => setPage("images"), dot)}
      {consoles > 0 && item("consoles", "Consoles", "terminal", consoleActive, openConsoles, count(consoles, true))}
      {item("settings", "Paramètres", "gear", !consoleActive && page === "settings", () => setPage("settings"))}

      <div className={`mt-auto flex flex-col gap-3 pt-4 ${rail ? "items-center" : ""}`}>
        {!rail && (
          <div className="flex flex-col gap-2.5 rounded-xl border border-line bg-panel p-3.5 text-[12.5px]">
            <div className="flex items-center justify-between">
              <span className="text-xs font-semibold tracking-wider text-muted uppercase">Hôte</span>
              <button
                type="button"
                aria-label="Vérifier l'hôte à nouveau"
                title="Vérifier l'hôte à nouveau"
                onClick={onRefreshHost}
                className="flex h-7 w-7 items-center justify-center rounded-md text-muted hover:bg-raise hover:text-fg"
              >
                <Icon name="refresh" size={14} />
              </button>
            </div>
            <div className="flex justify-between gap-2">
              <span className="text-muted">QEMU</span>
              <span className={`font-mono ${host.qemu_path ? "text-ok" : "text-bad"}`}>{qemuText}</span>
            </div>
            <div className="flex justify-between gap-2" title={host.accel_detail}>
              <span className="text-muted">Accélération</span>
              <span className={`font-mono ${accelOk ? "text-ok" : "text-warn"}`}>{host.checked ? host.accel.toUpperCase() : "…"}</span>
            </div>
            {budget && (
              <div
                className="flex flex-col gap-1.5"
                title={`Réserve hôte : ${fmtGbFromMb(budget.reserve_mb)} · disponible : ${fmtGbFromMb(budget.available_mb)}`}
              >
                <div className="flex justify-between gap-2">
                  <span className="text-muted">RAM</span>
                  <span className="font-mono whitespace-nowrap">
                    {fmtGbFromMb(budget.allocated_mb)} / {fmtGbFromMb(budget.total_mb)}
                  </span>
                </div>
                <div className="h-1.5 overflow-hidden rounded-full bg-line2">
                  <div className="h-full rounded-full bg-blue" style={{ width: `${Math.min(100, used * 100)}%` }} />
                </div>
              </div>
            )}
            <div className="flex justify-between gap-2" title={host.data_dir}>
              <span className="text-muted">Stockage</span>
              <span className="truncate font-mono">
                {host.data_dir ? host.data_dir.slice(0, 3) : "—"}
                {host.free_disk_bytes != null ? ` · ${fmtBytes(host.free_disk_bytes)}` : ""}
              </span>
            </div>
          </div>
        )}
        <button
          type="button"
          onClick={onCutAll}
          disabled={!canCut}
          aria-label="Couper Internet partout"
          title={canCut ? "Couper Internet pour toutes les sessions" : "Aucune session n'a Internet actif"}
          className={`flex min-h-11 flex-none items-center justify-center gap-2 rounded-[10px] border border-bad-dim bg-bad-bg font-semibold text-bad hover:bg-bad/15 ${
            rail ? "w-11" : ""
          }`}
        >
          <Icon name="power" size={16} />
          {!rail && "Couper Internet partout"}
        </button>
      </div>
    </nav>
  );
}
