import { useMemo, useState } from "react";
import type { BaseImage, HostInfo, QmpLogEntry, RamBudget, Session, Settings } from "../lib/types";
import { api, errorText } from "../lib/api";
import { fmtTime } from "../lib/format";
import { ROW_GRID, SessionRow, type CardAction } from "../components/SessionRow";
import { DeleteDialog, EditConfigDialog, InjectDialog, NewSessionDialog, ResetDialog, StopDialog } from "../components/dialogs";
import { PageShell } from "../components/PageShell";
import { Button, Icon, Modal } from "../components/ui";

type Filter = "all" | "active" | "windows" | "linux";

type Dialog =
  | { kind: "new" }
  | { kind: "edit" | "stop" | "reset" | "delete" | "inject"; id: string }
  | { kind: "log" }
  | null;

export function SessionsPage({
  sessions,
  bases,
  settings,
  host,
  budget,
  log,
  notify,
  goImages,
  openConsole,
  newFor,
  clearNewFor,
}: {
  sessions: Session[];
  bases: BaseImage[];
  settings: Settings;
  host: HostInfo;
  budget: RamBudget | null;
  log: QmpLogEntry[];
  notify: (text: string, tone?: "ok" | "error") => void;
  goImages: () => void;
  openConsole: (id: string) => void;
  /** Demande de création venue de la page Images (image présélectionnée). */
  newFor: string | null;
  clearNewFor: () => void;
}) {
  const integrated = settings.display !== "gtk" && settings.display !== "sdl";
  const [dialog, setDialog] = useState<Dialog>(newFor ? { kind: "new" } : null);
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const running = sessions.filter((s) => s.status !== "stopped");
  const online = running.filter((s) => s.network_mode !== "offline" && s.link_up);
  const current = dialog && "id" in dialog ? sessions.find((s) => s.id === dialog.id) : undefined;
  const names = Object.fromEntries(sessions.map((s) => [s.id, s.name]));
  const baseLabels = Object.fromEntries(bases.map((b) => [b.id, b.label]));
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return sessions.filter((s) => {
      if (filter === "active" && s.status === "stopped") return false;
      if (filter === "windows" && s.os !== "windows") return false;
      if (filter === "linux" && s.os !== "linux") return false;
      return !q || s.name.toLowerCase().includes(q);
    });
  }, [sessions, filter, query]);
  const filters: { id: Filter; label: string }[] = [
    { id: "all", label: `Toutes · ${sessions.length}` },
    { id: "active", label: `Actives · ${running.length}` },
    { id: "windows", label: "Windows" },
    { id: "linux", label: "Linux" },
  ];
  const last = log[0];

  const withBusy = async (id: string, fn: () => Promise<unknown>, okText?: string) => {
    setBusy((b) => ({ ...b, [id]: true }));
    try {
      await fn();
      if (okText) notify(okText);
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy((b) => ({ ...b, [id]: false }));
    }
  };

  const onAction = (s: Session, a: CardAction) => {
    switch (a) {
      case "start":
        return withBusy(s.id, async () => {
          await api.start(s.id);
          if (integrated) openConsole(s.id);
        }, `« ${s.name} » démarrée`);
      case "reconnect":
        if (integrated && s.vnc_ws_port) return openConsole(s.id);
        return withBusy(s.id, () => api.reconnect(s.id));
      case "toggleNet":
        return withBusy(
          s.id,
          () => api.setInternet(s.id, !s.link_up),
          s.status === "stopped" ? undefined : s.link_up ? `Internet coupé pour « ${s.name} »` : `Internet rétabli pour « ${s.name} »`,
        );
      case "pause":
        return withBusy(s.id, () => api.pause(s.id, true));
      case "resume":
        return withBusy(s.id, () => api.pause(s.id, false));
      default:
        setDialog({ kind: a, id: s.id });
    }
  };


  return (
    <PageShell
      title="Sessions"
      subtitle={`${sessions.length} session(s) · ${running.length} active(s) · ${online.length} avec Internet · clones jetables des images de base`}
      actions={
        <>
          <label className="flex min-h-10 w-60 items-center gap-2 rounded-[10px] border border-line2 bg-panel px-3 text-muted focus-within:border-blue">
            <Icon name="search" size={16} />
            <span className="sr-only">Rechercher une session</span>
            <input
              type="search"
              placeholder="Rechercher"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              className="min-w-0 flex-1 bg-transparent text-fg outline-none placeholder:text-faint"
            />
          </label>
          <Button variant="primary" onClick={() => setDialog({ kind: "new" })}>
            <Icon name="plus" size={16} /> Nouvelle session
          </Button>
        </>
      }
      toolbar={
        sessions.length > 0 &&
        filters.map((f) => (
          <button
            key={f.id}
            type="button"
            aria-pressed={filter === f.id}
            onClick={() => setFilter(f.id)}
            className={`min-h-8 rounded-full border px-3.5 text-[13px] ${
              filter === f.id ? "border-blue bg-blue-bg text-[#cfe0ff]" : "border-line2 text-fg2 hover:bg-raise"
            }`}
          >
            {f.label}
          </button>
        ))
      }
      footer={
        <>
          <Icon name="list" size={14} />
          {last ? (
            <span className="min-w-0 flex-1 truncate font-mono text-fg2">
              {fmtTime(last.at)} · {names[last.session] ?? last.session} · {last.command} ·{" "}
              <span className={last.ok ? "text-ok" : "text-bad"}>{last.result}</span>
            </span>
          ) : (
            <span className="flex-1">Aucune commande envoyée aux VM pour l'instant.</span>
          )}
          <button
            type="button"
            onClick={() => setDialog({ kind: "log" })}
            className="min-h-7 rounded-lg border border-line2 px-2.5 text-fg2 hover:bg-raise"
          >
            Journal QMP
          </button>
        </>
      }
    >
      {sessions.length === 0 ? (
        <div className="flex flex-col items-start gap-3 rounded-xl border border-dashed border-line2 p-8">
          <h2 className="text-lg font-semibold">Aucune session</h2>
          <p className="max-w-xl text-muted">
            Préparez d'abord une image de base (Linux en 1 clic, Windows en installation automatique), puis créez une session :
            chaque session est un clone isolé que vous pouvez supprimer à tout moment.
          </p>
          <div className="flex gap-2">
            <Button variant="primary" onClick={goImages}>
              Préparer une image
            </Button>
            <Button onClick={() => setDialog({ kind: "new" })}>Nouvelle session</Button>
          </div>
        </div>
      ) : (
        <section aria-label="Liste des sessions" className="min-w-[820px]">
          <div className={`${ROW_GRID} px-4 pb-2.5 text-xs font-medium text-muted`}>
            <span>Session</span>
            <span>Réseau</span>
            <span>Ressources</span>
            <span>Dernière ouverture</span>
            <span className="text-right">Actions</span>
          </div>
          <div className="flex flex-col gap-2">
            {shown.map((s) => (
              <SessionRow
                key={s.id}
                s={s}
                baseLabel={baseLabels[s.base_image] ?? s.base_image}
                busy={!!busy[s.id]}
                onAction={(a) => onAction(s, a)}
              />
            ))}
            {shown.length === 0 && <div className="px-4 py-6 text-muted">Aucune session ne correspond.</div>}
          </div>
        </section>
      )}

      {dialog?.kind === "log" && (
        <Modal title="Journal QMP" onClose={() => setDialog(null)} width="max-w-3xl">
          <div className="flex max-h-[60vh] flex-col gap-1.5 overflow-auto">
            {log.length === 0 && <div className="text-muted">Aucune commande pour l'instant.</div>}
            {log.map((l, i) => (
              <div key={`${l.at}-${i}`} className="flex flex-wrap gap-3 font-mono text-xs leading-relaxed">
                <span className="text-faint">{fmtTime(l.at)}</span>
                <span className="text-link">{names[l.session] ?? l.session}</span>
                <span className="min-w-[260px] flex-1 break-all text-fg2">{l.command}</span>
                <span className={l.ok ? "text-ok" : "text-bad"}>{l.result}</span>
              </div>
            ))}
          </div>
        </Modal>
      )}
      {dialog?.kind === "new" && (
        <NewSessionDialog
          bases={bases}
          settings={settings}
          host={host}
          budget={budget}
          initialBase={newFor ?? undefined}
          onClose={() => {
            setDialog(null);
            clearNewFor();
          }}
          onCreate={async (req) => {
            const s = await api.create(req);
            notify(`Session « ${s.name} » créée`);
            if (req.start_now && integrated) openConsole(s.id);
          }}
        />
      )}
      {current && dialog?.kind === "edit" && (
        <EditConfigDialog
          session={current}
          settings={settings}
          host={host}
          onClose={() => setDialog(null)}
          onSave={(ram, vcpu, mode) => api.updateConfig(current.id, ram, vcpu, mode)}
        />
      )}
      {current && dialog?.kind === "stop" && (
        <StopDialog session={current} onClose={() => setDialog(null)} onStop={(force) => api.stop(current.id, force)} />
      )}
      {current && dialog?.kind === "reset" && (
        <ResetDialog
          session={current}
          onClose={() => setDialog(null)}
          onReset={async () => {
            await api.reset(current.id);
            notify(`« ${current.name} » réinitialisée`);
          }}
        />
      )}
      {current && dialog?.kind === "delete" && (
        <DeleteDialog
          session={current}
          onClose={() => setDialog(null)}
          onDelete={async () => {
            await api.remove(current.id);
            notify(`« ${current.name} » supprimée définitivement`);
          }}
        />
      )}
      {current && dialog?.kind === "inject" && (
        <InjectDialog
          session={current}
          onClose={() => setDialog(null)}
          onInject={async (files) => {
            await api.inject(current.id, files);
            notify(`${files.length} fichier(s) montés dans « ${current.name} »`);
          }}
          onEject={() => api.eject(current.id)}
        />
      )}
    </PageShell>
  );
}
