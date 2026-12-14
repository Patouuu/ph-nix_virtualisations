import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { BaseImage, CreateSessionRequest, DriveInfo, HostInfo, NetworkMode, RamBudget, Session, Settings } from "../lib/types";
import { fmtBytes, fmtMb, MODE_LABEL, NET_STYLE, netState } from "../lib/format";
import { api, errorText } from "../lib/api";
import { Button, Field, inputClass, Modal } from "./ui";

function ErrorBox({ error }: { error: string | null }) {
  if (!error) return null;
  return (
    <div role="alert" className="mt-4 rounded-[10px] border border-bad-line bg-bad/10 px-3.5 py-3 text-bad-soft">
      {error}
    </div>
  );
}

/** Exécute une action asynchrone avec état « occupé » et erreur affichée. */
function useRunner() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (fn: () => Promise<unknown>, onOk?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onOk?.();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}

// ------------------------------------------------------------------ réseau & ressources

function NetworkPicker({ mode, onChange }: { mode: NetworkMode; onChange: (m: NetworkMode) => void }) {
  const offline = mode === "offline";
  const lan = mode === "lan_approved";
  const card = (selected: boolean) =>
    `flex w-full items-start gap-3 rounded-[10px] border-2 bg-inset p-3 text-left ${selected ? "border-blue" : "border-line2"}`;
  return (
    <fieldset className="flex flex-col gap-2.5">
      <legend className="mb-2 font-semibold">Réseau au démarrage</legend>
      <button type="button" aria-pressed={offline} className={card(offline)} onClick={() => onChange("offline")}>
        <span className="min-w-[120px] font-semibold text-ok">offline</span>
        <span className="text-fg2">Aucune carte réseau. Isolement total dès le boot.</span>
      </button>
      <button type="button" aria-pressed={!offline} className={card(!offline)} onClick={() => onChange(lan ? "lan_approved" : "internet_only")}>
        <span className="min-w-[120px] font-semibold text-warn">internet_only</span>
        <span className="text-fg2">
          Internet via la pile filtrante de Phénix : LAN, box et PC hôte injoignables. Coupe-circuit à chaud. Recommandé.
        </span>
      </button>
      <label
        className={`flex items-start gap-3 rounded-[10px] border border-dashed p-3 ${
          lan ? "border-bad-line bg-bad/10" : "border-line2"
        } ${offline ? "opacity-45" : ""}`}
      >
        <input
          type="checkbox"
          className="mt-0.5 h-5 w-5 flex-none accent-bad-line"
          checked={lan}
          disabled={offline}
          onChange={(e) => onChange(e.target.checked ? "lan_approved" : "internet_only")}
        />
        <span className="flex flex-col gap-1">
          <span className="font-semibold">Autoriser l'accès au réseau local (LAN) pour cette session</span>
          <span className="text-[13px] text-bad-soft">
            La VM pourra joindre votre PC, votre box et les appareils du réseau (NAT QEMU standard). À n'activer que pour une
            VM de confiance.
          </span>
        </span>
      </label>
    </fieldset>
  );
}

function Resources({
  ram,
  vcpu,
  setRam,
  setVcpu,
  host,
  settings,
  budget,
}: {
  ram: number;
  vcpu: number;
  setRam: (n: number) => void;
  setVcpu: (n: number) => void;
  host: HostInfo;
  settings: Settings;
  budget: RamBudget | null;
}) {
  const maxRam = Math.max(1024, Math.floor((host.total_ram_mb - settings.host_reserve_mb) / 512) * 512);
  const threads = Math.max(1, host.cpu_threads);
  const over = budget !== null && ram > budget.available_mb;
  return (
    <div className="grid grid-cols-2 gap-5">
      <div className="flex flex-col gap-2">
        <div className="flex justify-between">
          <label htmlFor="ram" className="font-semibold">
            RAM
          </label>
          <span className={`font-mono ${over ? "text-bad" : ""}`}>{fmtMb(ram)}</span>
        </div>
        <input id="ram" type="range" min={512} max={maxRam} step={512} value={Math.min(ram, maxRam)} onChange={(e) => setRam(Number(e.target.value))} />
        <div className="text-xs text-muted">
          Défaut : {fmtMb(settings.default_ram_mb)} · disponible : {budget ? fmtMb(budget.available_mb) : "…"}
        </div>
      </div>
      <div className="flex flex-col gap-2">
        <div className="flex justify-between">
          <label htmlFor="cpu" className="font-semibold">
            vCPU
          </label>
          <span className="font-mono">{vcpu}</span>
        </div>
        <input id="cpu" type="range" min={1} max={threads} step={1} value={Math.min(vcpu, threads)} onChange={(e) => setVcpu(Number(e.target.value))} />
        <div className="text-xs text-muted">
          Défaut : {settings.default_vcpu} · hôte : {threads} threads
        </div>
      </div>
    </div>
  );
}

function RamWarning({ ram, budget }: { ram: number; budget: RamBudget | null }) {
  if (!budget || ram <= budget.available_mb) return null;
  return (
    <div role="alert" className="rounded-[10px] border border-bad-line bg-bad/10 px-3.5 py-3 text-bad-soft">
      Garde-fou RAM : {fmtMb(ram)} dépasse la mémoire disponible ({fmtMb(budget.available_mb)} après la réserve hôte de{" "}
      {fmtMb(budget.reserve_mb)} et {fmtMb(budget.allocated_mb)} déjà alloués). La session ne pourra pas démarrer tant que
      d'autres sessions tournent.
    </div>
  );
}

function qemuPreview(mode: NetworkMode, ram: number, vcpu: number, accel: string): string {
  const acc = accel === "whpx" ? "-accel whpx -accel tcg" : accel === "whpx-compat" ? "-accel whpx,kernel-irqchip=off -accel tcg" : accel === "kvm" ? "-accel kvm" : "-accel tcg";
  const net =
    mode === "offline"
      ? "-nic none"
      : mode === "lan_approved"
        ? "-netdev user,id=net0\n-device <nic>,netdev=net0"
        : "-netdev stream,id=net0,addr.host=127.0.0.1,…\n  → pile filtrante Phénix (LAN/hôte bloqués)";
  return `${acc}\n-m ${ram} -smp ${vcpu}\n${net}\n-qmp tcp:127.0.0.1:<port>,server=on,wait=off`;
}

// ------------------------------------------------------------------ emplacement du disque

const SEP = navigator.userAgent.includes("Windows") ? "\\" : "/";

function joinPath(dir: string, ...parts: string[]) {
  return [dir.replace(/[\\/]+$/, ""), ...parts].join(SEP);
}

/** Choix du disque/dossier qui contiendra le disque de la VM. `value` null = dossier par défaut. */
export function DiskPicker({ value, onChange, maxSize }: { value: string | null; onChange: (dir: string | null) => void; maxSize: string }) {
  const [drives, setDrives] = useState<DriveInfo[]>([]);
  const [defaultDir, setDefaultDir] = useState("");
  const [customFree, setCustomFree] = useState<number | null>(null);
  useEffect(() => {
    api.drives().then(setDrives).catch(() => {});
    api.storageDir().then((d) => setDefaultDir(joinPath(d, "sessions"))).catch(() => {});
  }, []);
  const effective = value ?? defaultDir;
  useEffect(() => {
    if (effective) api.freeSpace(effective).then(setCustomFree).catch(() => setCustomFree(null));
  }, [effective]);

  const driveOf = (path: string) =>
    drives
      .filter((d) => path.toLowerCase().startsWith(d.mount.toLowerCase()))
      .sort((a, b) => b.mount.length - a.mount.length)[0];
  const current = driveOf(effective);
  const dirFor = (d: DriveInfo) => (driveOf(defaultDir)?.mount === d.mount ? null : joinPath(d.mount, "Phenix", "sessions"));
  const lowSpace = current ? current.system && current.free_bytes < 80e9 : customFree !== null && customFree < 40e9;

  const browse = async () => {
    const r = await open({ directory: true, multiple: false, title: "Dossier du disque de la VM" });
    if (typeof r === "string") onChange(r);
  };

  return (
    <fieldset className="flex flex-col gap-2">
      <legend className="mb-2 font-semibold">Emplacement du disque de la VM</legend>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(170px,1fr))] gap-2.5">
        {drives.map((d) => {
          const selected = current?.mount === d.mount;
          const used = d.total_bytes ? 1 - d.free_bytes / d.total_bytes : 0;
          const tag = d.system ? "Système" : d.removable ? "Amovible" : driveOf(defaultDir)?.mount === d.mount ? "Par défaut" : "";
          return (
            <button
              key={d.mount}
              type="button"
              aria-pressed={selected}
              onClick={() => onChange(dirFor(d))}
              className={`flex flex-col gap-1.5 rounded-[10px] border-2 bg-inset px-3 py-2.5 text-left ${selected ? "border-blue" : "border-line2"}`}
            >
              <div className="flex justify-between gap-1.5">
                <span className="font-semibold">{d.mount}{d.name ? ` ${d.name}` : ""}</span>
                <span className={`text-[11px] ${d.system ? "text-warn" : "text-muted"}`}>{tag}</span>
              </div>
              <div className="h-1.5 overflow-hidden rounded-full bg-line">
                <div className={`h-full ${used > 0.85 ? "bg-bad-line" : used > 0.6 ? "bg-warn" : "bg-ok-line"}`} style={{ width: `${used * 100}%` }} />
              </div>
              <div className="text-xs text-muted">{fmtBytes(d.free_bytes)} libres</div>
            </button>
          );
        })}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <code className="min-w-[240px] flex-1 font-mono text-xs break-all text-fg2">{effective || "…"}</code>
        <Button size="sm" onClick={browse}>
          Autre dossier…
        </Button>
        {value !== null && (
          <Button size="sm" variant="plain" onClick={() => onChange(null)}>
            Par défaut
          </Button>
        )}
      </div>
      <div className="text-xs text-muted">Le disque grossit au fur et à mesure (jusqu'à {maxSize}). Défaut réglable dans les paramètres.</div>
      {lowSpace && (
        <div role="alert" className="rounded-[10px] border border-warn-line bg-warn/10 px-3 py-2.5 text-[13px] text-warn">
          Peu d'espace libre ici ({fmtBytes(current?.free_bytes ?? customFree ?? 0)}) : cette VM pourrait remplir ce disque. Choisissez-en
          un autre si possible.
        </div>
      )}
    </fieldset>
  );
}

// ------------------------------------------------------------------ nouvelle session

export function NewSessionDialog({
  bases,
  settings,
  host,
  budget,
  initialBase,
  onClose,
  onCreate,
}: {
  bases: BaseImage[];
  settings: Settings;
  host: HostInfo;
  budget: RamBudget | null;
  /** Image présélectionnée (bouton « Nouvelle session » d'une image). */
  initialBase?: string;
  onClose: () => void;
  onCreate: (req: CreateSessionRequest) => Promise<unknown>;
}) {
  const ready = bases.filter((b) => b.status === "ready");
  const [name, setName] = useState(`session-${new Date().toISOString().slice(5, 10).replace("-", "")}`);
  const [base, setBase] = useState(ready.find((b) => b.id === initialBase)?.id ?? ready[0]?.id ?? "");
  const [ram, setRam] = useState(settings.default_ram_mb);
  const [vcpu, setVcpu] = useState(Math.min(settings.default_vcpu, Math.max(1, host.cpu_threads)));
  const [mode, setMode] = useState<NetworkMode>(settings.default_network_mode === "lan_approved" ? "internet_only" : settings.default_network_mode);
  const [startNow, setStartNow] = useState(true);
  const [diskDir, setDiskDir] = useState<string | null>(null);
  const { busy, error, run } = useRunner();
  const over = budget !== null && ram > budget.available_mb;
  const baseOs = ready.find((b) => b.id === base)?.os;
  const net = NET_STYLE[netState({ network_mode: mode, link_up: true })];

  return (
    <Modal
      title="Nouvelle session"
      onClose={onClose}
      width="max-w-[980px]"
      footer={
        <>
          <label className="mr-auto flex items-center gap-2 text-fg2">
            <input type="checkbox" className="h-5 w-5" checked={startNow} onChange={(e) => setStartNow(e.target.checked)} />
            Démarrer immédiatement
          </label>
          <Button variant="plain" onClick={onClose}>
            Annuler
          </Button>
          <Button
            variant="go"
            disabled={busy || !base || !name.trim() || (startNow && over)}
            onClick={() => run(() => onCreate({ name: name.trim(), base_image: base, ram_mb: ram, vcpu, network_mode: mode, start_now: startNow, disk_dir: diskDir }), onClose)}
          >
            {busy ? "Création…" : startNow ? "Créer et démarrer" : "Créer"}
          </Button>
        </>
      }
    >
      <p className="-mt-1 mb-5 text-muted">Clone Copy-on-Write de l'image mère — aucun dossier de l'hôte n'est partagé.</p>
      {ready.length === 0 ? (
        <div className="rounded-[10px] border border-warn-line bg-warn/10 p-4 text-warn">
          Aucune image de base n'est prête. Préparez-en une dans l'onglet « Images de base ».
        </div>
      ) : (
        <div className="flex flex-wrap gap-6">
          <div className="flex min-w-0 flex-[999_1_480px] flex-col gap-6">
            <Field label="Nom de la session" htmlFor="ns-name">
              <input id="ns-name" className={`${inputClass} font-mono`} value={name} onChange={(e) => setName(e.target.value)} />
            </Field>
            <fieldset className="flex flex-col gap-2">
              <legend className="mb-2 font-semibold">Image de base</legend>
              <div className="grid grid-cols-2 gap-3">
                {ready.map((b) => (
                  <button
                    key={b.id}
                    type="button"
                    aria-pressed={base === b.id}
                    onClick={() => setBase(b.id)}
                    className={`min-h-16 rounded-[10px] border-2 bg-inset p-3 text-left ${base === b.id ? "border-blue" : "border-line2"}`}
                  >
                    <div className="font-semibold">{b.label}</div>
                    <div className="mt-0.5 text-xs text-muted">
                      {b.file} · <span className="text-ok">prête</span>
                    </div>
                  </button>
                ))}
              </div>
            </fieldset>
            <DiskPicker value={diskDir} onChange={setDiskDir} maxSize={baseOs === "windows" ? "64 Go" : "32 Go"} />
            <Resources ram={ram} vcpu={vcpu} setRam={setRam} setVcpu={setVcpu} host={host} settings={settings} budget={budget} />
            <RamWarning ram={ram} budget={budget} />
            <NetworkPicker mode={mode} onChange={setMode} />
          </div>
          <aside className="flex min-w-0 flex-[1_1_280px] flex-col gap-4 rounded-xl bg-inset p-5">
            <h3 className="text-sm font-semibold">Récapitulatif</h3>
            <div className={`rounded-[10px] border p-3 ${net.border}`}>
              <div className="text-xs text-muted">Mode effectif</div>
              <div className="mt-0.5 font-mono">{MODE_LABEL[mode]}</div>
              <div className={`mt-1.5 font-semibold ${net.text}`}>{net.label}</div>
            </div>
            <div className="flex flex-col gap-1.5">
              <div className="text-xs text-muted">Arguments QEMU</div>
              <code className="block whitespace-pre-wrap break-all rounded-lg bg-deep p-2.5 font-mono text-xs leading-relaxed text-fg2">
                {qemuPreview(mode, ram, vcpu, host.accel)}
              </code>
            </div>
            <div className="text-xs leading-normal text-muted">
              Les fichiers n'entrent dans la VM que par injection ISO ponctuelle, en lecture seule.
            </div>
          </aside>
        </div>
      )}
      <ErrorBox error={error} />
    </Modal>
  );
}

// ------------------------------------------------------------------ modifier la config

export function EditConfigDialog({
  session,
  settings,
  host,
  onClose,
  onSave,
}: {
  session: Session;
  settings: Settings;
  host: HostInfo;
  onClose: () => void;
  onSave: (ram: number, vcpu: number, mode: NetworkMode) => Promise<unknown>;
}) {
  const [ram, setRam] = useState(session.ram_mb);
  const [vcpu, setVcpu] = useState(session.vcpu);
  const [mode, setMode] = useState<NetworkMode>(session.network_mode);
  const { busy, error, run } = useRunner();
  return (
    <Modal
      title={
        <>
          Modifier la config · <span className="font-mono font-medium">{session.name}</span>
        </>
      }
      onClose={onClose}
      width="max-w-2xl"
      footer={
        <>
          <Button variant="plain" onClick={onClose}>
            Annuler
          </Button>
          <Button variant="go" disabled={busy} onClick={() => run(() => onSave(ram, vcpu, mode), onClose)}>
            Enregistrer
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5">
        <p className="text-[13px] text-muted">Disponible uniquement quand la session est arrêtée.</p>
        <Resources ram={ram} vcpu={vcpu} setRam={setRam} setVcpu={setVcpu} host={host} settings={settings} budget={null} />
        <NetworkPicker mode={mode} onChange={setMode} />
      </div>
      <ErrorBox error={error} />
    </Modal>
  );
}

// ------------------------------------------------------------------ arrêt

export function StopDialog({ session, onClose, onStop }: { session: Session; onClose: () => void; onStop: (force: boolean) => Promise<unknown> }) {
  const { busy, error, run } = useRunner();
  const choice = "w-full rounded-[10px] bg-inset p-3.5 text-left disabled:opacity-50";
  return (
    <Modal title={`Arrêter « ${session.name} »`} onClose={onClose}>
      <div className="flex flex-col gap-3.5">
        <button type="button" disabled={busy} className={`${choice} border-2 border-blue`} onClick={() => run(() => onStop(false), onClose)}>
          <div className="font-semibold">Arrêt propre (ACPI)</div>
          <div className="mt-1 text-[13px] text-muted">QMP system_powerdown — le système invité s'éteint normalement.</div>
        </button>
        <button type="button" disabled={busy} className={`${choice} border border-line2`} onClick={() => run(() => onStop(true), onClose)}>
          <div className="font-semibold text-bad">Arrêt forcé</div>
          <div className="mt-1 text-[13px] text-muted">QMP quit puis arrêt du processus si besoin. Risque de perte de données dans la VM.</div>
        </button>
        <div className="text-xs text-muted">Le disque qcow2 est conservé : la session reste reprenable.</div>
      </div>
      <ErrorBox error={error} />
    </Modal>
  );
}

// ------------------------------------------------------------------ réinitialisation

export function ResetDialog({ session, onClose, onReset }: { session: Session; onClose: () => void; onReset: () => Promise<unknown> }) {
  const { busy, error, run } = useRunner();
  return (
    <Modal
      title="Réinitialiser à zéro ?"
      titleClass="text-warn"
      onClose={onClose}
      footer={
        <>
          <Button variant="plain" onClick={onClose}>
            Annuler
          </Button>
          <Button variant="warn" disabled={busy} onClick={() => run(onReset, onClose)}>
            Réinitialiser
          </Button>
        </>
      }
    >
      <p className="leading-normal text-fg2">
        Le clone <span className="font-mono text-xs">{session.id}.qcow2</span> de <strong>{session.name}</strong> est supprimé puis
        recréé depuis <span className="font-mono text-xs">base-{session.base_image}.qcow2</span>. Logiciels et fichiers installés
        sont perdus ; nom, RAM, vCPU et mode réseau sont conservés.
      </p>
      <ErrorBox error={error} />
    </Modal>
  );
}

// ------------------------------------------------------------------ suppression

export function DeleteDialog({ session, onClose, onDelete }: { session: Session; onClose: () => void; onDelete: () => Promise<unknown> }) {
  const [typed, setTyped] = useState("");
  const { busy, error, run } = useRunner();
  const running = session.status !== "stopped";
  return (
    <Modal
      title="Supprimer définitivement ?"
      titleClass="text-bad"
      onClose={onClose}
      footer={
        <>
          <Button variant="plain" onClick={onClose}>
            Annuler
          </Button>
          <Button variant="danger" disabled={busy || typed !== session.name} onClick={() => run(onDelete, onClose)}>
            {busy ? "Suppression…" : "Supprimer tout"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        <p className="leading-normal text-fg2">
          Cette action est irréversible pour <code className="font-mono text-fg">{session.name}</code> :
        </p>
        <ul className="list-disc pl-5 leading-7 text-fg2">
          {running && <li>arrêt forcé du processus QEMU{session.pid ? ` (PID ${session.pid})` : ""}</li>}
          <li>
            suppression du disque <span className="font-mono text-xs">{session.disk_path}</span>
          </li>
          <li>suppression de l'entrée dans sessions.json</li>
        </ul>
        <Field label="Tapez le nom de la session pour confirmer" htmlFor="del-confirm">
          <input
            id="del-confirm"
            className={`${inputClass} border-bad-line font-mono`}
            value={typed}
            autoComplete="off"
            onChange={(e) => setTyped(e.target.value)}
          />
        </Field>
      </div>
      <ErrorBox error={error} />
    </Modal>
  );
}

// ------------------------------------------------------------------ injection

export function InjectDialog({
  session,
  onClose,
  onInject,
  onEject,
}: {
  session: Session;
  onClose: () => void;
  onInject: (files: string[]) => Promise<unknown>;
  onEject: () => Promise<unknown>;
}) {
  const [files, setFiles] = useState<string[]>([]);
  const { busy, error, run } = useRunner();
  const pick = async () => {
    const r = await open({ multiple: true, directory: false, title: "Fichiers à injecter dans la VM" });
    if (Array.isArray(r)) setFiles(r);
    else if (typeof r === "string") setFiles([r]);
  };
  return (
    <Modal
      title="Injecter un fichier"
      onClose={onClose}
      footer={
        <>
          {session.injected_iso && (
            <Button variant="plain" disabled={busy} onClick={() => run(onEject, onClose)}>
              Éjecter l'ISO actuelle
            </Button>
          )}
          <Button variant="primary" disabled={busy || files.length === 0} onClick={() => run(() => onInject(files), onClose)}>
            {busy ? "Création de l'ISO…" : "Monter dans la VM"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        <p className="leading-normal text-fg2">
          Les fichiers sont emballés dans une mini-ISO temporaire <strong>en lecture seule</strong>, montée comme lecteur CD dans
          la VM. Aucun dossier de l'hôte n'est partagé. L'ISO est supprimée à l'éjection ou à l'arrêt de la session.
        </p>
        <button type="button" onClick={pick} className="rounded-[10px] border border-dashed border-line2 p-4 text-left hover:bg-raise">
          {files.length === 0 ? (
            <span className="text-muted">Choisir un ou plusieurs fichiers…</span>
          ) : (
            <span className="flex flex-col gap-1 font-mono text-[13px]">
              {files.map((f) => (
                <span key={f} className="break-all">
                  {f.split(/[\\/]/).pop()}
                </span>
              ))}
            </span>
          )}
        </button>
        {session.injected_iso && <div className="text-xs text-warn">Une ISO est déjà montée : elle sera remplacée.</div>}
      </div>
      <ErrorBox error={error} />
    </Modal>
  );
}
