import { useCallback, useState } from "react";
import type { BaseImage, PrepProgress, Session } from "../lib/types";
import { api, errorText } from "../lib/api";
import { fmtGbFromMb, netState } from "../lib/format";
import { ConsoleView, type ConsoleHandle } from "../components/ConsoleView";
import { InjectDialog, StopDialog } from "../components/dialogs";
import { Badge, Button, Icon, IconButton, Menu } from "../components/ui";

const DOT = { iso: "bg-ok", inet: "bg-warn", lan: "bg-bad" } as const;

/** Onglet de console d'une préparation d'image : `prep:<id de base>`. */
export const PREP_PREFIX = "prep:";

function NetBadge({ s }: { s: Session }) {
  if (s.network_mode === "offline") return <Badge tone="ok" dot>Hors ligne</Badge>;
  if (!s.link_up) return <Badge tone="muted" dot>Internet coupé</Badge>;
  if (s.network_mode === "lan_approved") return <Badge tone="bad" dot>Réseau local</Badge>;
  return <Badge tone="warn" dot>Internet seul</Badge>;
}

function Tab({ id, label, dot, active, onSelect, onClose }: { id: string; label: string; dot: string; active: boolean; onSelect: () => void; onClose: () => void }) {
  return (
    <div key={id} className={`flex min-h-10 flex-none items-center rounded-t-[10px] border border-b-0 ${active ? "border-line bg-panel" : "border-transparent"}`}>
      <button
        type="button"
        role="tab"
        aria-selected={active}
        onClick={onSelect}
        className={`flex min-h-10 items-center gap-2 pr-1.5 pl-3.5 text-[13px] ${active ? "font-semibold text-fg" : "text-muted hover:text-fg2"}`}
      >
        <span className={`h-2 w-2 rounded-full ${dot}`} />
        {label}
      </button>
      <button
        type="button"
        aria-label={`Fermer l'onglet ${label}`}
        onClick={onClose}
        className="mr-1 flex h-[30px] w-[30px] items-center justify-center rounded-md text-muted hover:bg-raise"
      >
        <Icon name="x" size={14} />
      </button>
    </div>
  );
}

const Divider = () => <span className="mx-1 h-[22px] w-px bg-line2" aria-hidden="true" />;

export function ConsolePage({
  sessions,
  bases = [],
  progress = {},
  open,
  active,
  setActive,
  close,
  notify,
  standalone = false,
}: {
  sessions: Session[];
  bases?: BaseImage[];
  progress?: Record<string, PrepProgress>;
  open: string[];
  active: string | null;
  setActive: (id: string) => void;
  close: (id: string) => void;
  notify: (text: string, tone?: "ok" | "error") => void;
  standalone?: boolean;
}) {
  const [fit, setFit] = useState(true);
  const [dialog, setDialog] = useState<"inject" | "stop" | null>(null);
  const [busy, setBusy] = useState(false);
  const [handle, setHandle] = useState<ConsoleHandle | null>(null);
  const onReady = useCallback((h: ConsoleHandle) => setHandle(h), []);
  const s = sessions.find((x) => x.id === active);

  const run = async (fn: () => Promise<unknown>, ok?: string) => {
    setBusy(true);
    try {
      await fn();
      if (ok) notify(ok);
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const tabs = open.map((id) => sessions.find((x) => x.id === id)).filter((x): x is Session => !!x);
  const prepTabs = open
    .filter((id) => id.startsWith(PREP_PREFIX))
    .map((id) => ({ id, base: bases.find((b) => b.id === id.slice(PREP_PREFIX.length)) }))
    .filter((t): t is { id: string; base: BaseImage } => !!t.base);
  const prep = prepTabs.find((t) => t.id === active);
  const prepProgress = prep ? progress[prep.base.id] : undefined;

  const viewTools = (
    <>
      <IconButton label={fit ? "Taille réelle" : "Ajuster à la fenêtre"} icon="fit" onClick={() => setFit((f) => !f)} />
      <IconButton label="Plein écran" icon="fullscreen" onClick={() => handle?.fullscreen()} />
    </>
  );

  return (
    <main className="flex h-full min-w-0 flex-1 flex-col bg-deep">
      {!standalone && (
        <div role="tablist" aria-label="Consoles ouvertes" className="flex flex-none items-end gap-1 overflow-x-auto border-b border-line bg-side px-3 pt-2">
          {tabs.map((t) => (
            <Tab
              key={t.id}
              id={t.id}
              label={t.name}
              dot={t.status === "stopped" ? "bg-faint" : DOT[netState(t)]}
              active={t.id === active}
              onSelect={() => setActive(t.id)}
              onClose={() => close(t.id)}
            />
          ))}
          {prepTabs.map((t) => (
            <Tab
              key={t.id}
              id={t.id}
              label={`Installation · ${t.base.label}`}
              dot="animate-pulse bg-blue"
              active={t.id === active}
              onSelect={() => setActive(t.id)}
              onClose={() => close(t.id)}
            />
          ))}
        </div>
      )}

      {prep ? (
        <>
          <div className="flex flex-none flex-wrap items-center gap-2 border-b border-line bg-panel px-4 py-2.5">
            <Badge tone="ok" dot>
              Hors ligne
            </Badge>
            <Divider />
            <Button size="sm" variant="plain" onClick={() => handle?.ctrlAltDel()}>
              Ctrl+Alt+Suppr
            </Button>
            <Button size="sm" variant="danger-outline" disabled={busy} onClick={() => run(() => api.cancelPrep(prep.base.id), "Préparation annulée")}>
              Annuler l'installation
            </Button>
            <span className="flex-1" />
            {viewTools}
          </div>

          <div className="flex min-h-0 flex-1 p-4">
            <ConsoleView
              key={prep.id}
              id={prep.id}
              label={`l'installation ${prep.base.label}`}
              running={prep.base.status === "preparing"}
              fetchInfo={() => api.prepConsole(prep.base.id)}
              waiting={prepProgress ? `${prepProgress.message} — l'écran apparaîtra au démarrage de la VM` : "En attente de la VM d'installation…"}
              stoppedText="La préparation est terminée."
              retryOnError
              fit={fit}
              onReady={onReady}
            />
          </div>

          <footer className="flex flex-none flex-wrap items-center gap-4 border-t border-line bg-side px-4 py-2 text-[12.5px] text-muted">
            <span className="text-fg2">{prepProgress?.message ?? "Préparation en cours"}</span>
            <span className="flex-1" />
            <span>Installation automatique : inutile d'intervenir. L'onglet se ferme à la fin.</span>
          </footer>
        </>
      ) : s ? (
        <>
          <div className="flex flex-none flex-wrap items-center gap-2 border-b border-line bg-panel px-4 py-2.5">
            <NetBadge s={s} />
            {s.network_mode !== "offline" && s.status !== "stopped" && (
              <Button
                size="sm"
                variant={s.link_up ? "danger" : "plain"}
                disabled={busy}
                onClick={() => run(() => api.setInternet(s.id, !s.link_up), s.link_up ? "Internet coupé" : "Internet rétabli")}
              >
                {s.link_up ? "Couper Internet" : "Rétablir Internet"}
              </Button>
            )}
            <Divider />
            {s.status === "stopped" ? (
              <Button size="sm" variant="primary" disabled={busy} onClick={() => run(() => api.start(s.id))}>
                Démarrer
              </Button>
            ) : (
              <>
                <Button size="sm" variant="plain" disabled={busy} onClick={() => handle?.ctrlAltDel()}>
                  Ctrl+Alt+Suppr
                </Button>
                <Button size="sm" variant="plain" disabled={busy} onClick={() => setDialog("inject")}>
                  Injecter un fichier
                </Button>
                {s.status === "paused" ? (
                  <Button size="sm" variant="primary" disabled={busy} onClick={() => run(() => api.pause(s.id, false))}>
                    Reprendre
                  </Button>
                ) : (
                  <Button size="sm" variant="plain" disabled={busy} onClick={() => setDialog("stop")}>
                    Arrêter
                  </Button>
                )}
              </>
            )}
            <span className="flex-1" />
            {viewTools}
            {!standalone && (
              <IconButton
                label="Détacher dans une fenêtre"
                icon="detach"
                onClick={() => {
                  api
                    .detachConsole(s.id)
                    .then(() => close(s.id))
                    .catch((e) => notify(errorText(e), "error"));
                }}
              />
            )}
            {s.status !== "stopped" && (
              <Menu
                label="Plus d'actions"
                items={[
                  s.status === "running" && { label: "Mettre en pause", onSelect: () => run(() => api.pause(s.id, true)) },
                  s.status === "paused" && { label: "Arrêter…", onSelect: () => setDialog("stop") },
                ]}
              />
            )}
          </div>

          <div className="flex min-h-0 flex-1 p-4">
            <ConsoleView
              key={s.id}
              id={s.id}
              label={s.name}
              running={s.status !== "stopped"}
              fetchInfo={() => api.console(s.id)}
              fit={fit}
              onReady={onReady}
            />
          </div>

          <footer className="flex flex-none flex-wrap items-center gap-4 border-t border-line bg-side px-4 py-2 text-[12.5px] text-muted">
            <span>
              {s.os === "windows" ? "Windows" : "Linux"} · {fmtGbFromMb(s.ram_mb)} · {s.vcpu} vCPU
            </span>
            <span className="text-fg2">Cliquez dans l'écran pour prendre la main ; cliquez en dehors pour la rendre.</span>
            <span className="flex-1" />
            <span>Écran local, mot de passe à usage unique</span>
          </footer>

          {dialog === "inject" && (
            <InjectDialog
              session={s}
              onClose={() => setDialog(null)}
              onInject={async (files) => {
                await api.inject(s.id, files);
                notify(`${files.length} fichier(s) montés dans la VM`);
              }}
              onEject={() => api.eject(s.id)}
            />
          )}
          {dialog === "stop" && <StopDialog session={s} onClose={() => setDialog(null)} onStop={(force) => api.stop(s.id, force)} />}
        </>
      ) : (
        <div className="flex flex-1 items-center justify-center text-muted">Aucune console ouverte.</div>
      )}
    </main>
  );
}
