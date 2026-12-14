import { useEffect, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { BaseImage, HostInfo, PrepProgress } from "../lib/types";
import { api, errorText } from "../lib/api";
import { fmtBytes, fmtDate } from "../lib/format";
import { PageShell } from "../components/PageShell";
import { Badge, Button, Field, inputClass, Menu, Modal, ProgressBar } from "../components/ui";
import { PREP_PREFIX } from "./ConsolePage";

const EVAL_PAGE = "https://www.microsoft.com/fr-fr/evalcenter/download-windows-11-enterprise";
const RETAIL_PAGE = "https://www.microsoft.com/fr-fr/software-download/windows11";

type Notify = (text: string, tone?: "ok" | "error") => void;

interface Def {
  id: string;
  title: string;
  /** Description quand l'image n'est pas préparée. */
  desc: string;
  os: "linux" | "windows";
  /** Téléchargement automatique (Linux, Windows évaluation). */
  auto: boolean;
  allowUrl?: boolean;
  allowKey?: boolean;
  page?: string;
}

const LINUX: Def[] = [
  { id: "ubuntu-24.04", title: "Ubuntu 24.04 LTS", desc: "Image cloud officielle · SHA-256 vérifié", os: "linux", auto: true },
  { id: "debian-13", title: "Debian 13", desc: "Image cloud officielle (genericcloud) · SHA-512 vérifié", os: "linux", auto: true },
];

const WINDOWS: Def[] = [
  {
    id: "windows-eval",
    title: "Windows 11 Entreprise — évaluation",
    desc: "ISO officielle téléchargée automatiquement · aucune clé · expire 90 jours après la préparation",
    os: "windows",
    auto: true,
    page: EVAL_PAGE,
  },
  {
    id: "windows-pro",
    title: "Windows 11 Pro",
    desc: "Votre ISO Microsoft (fichier ou lien) · votre clé, ou clé générique non activée",
    os: "windows",
    auto: false,
    allowUrl: true,
    allowKey: true,
    page: RETAIL_PAGE,
  },
  {
    id: "windows-home",
    title: "Windows 11 Famille",
    desc: "Même ISO que Pro, édition Famille sélectionnée",
    os: "windows",
    auto: false,
    allowUrl: true,
    allowKey: true,
    page: RETAIL_PAGE,
  },
  { id: "windows-custom", title: "ISO Windows personnalisée", desc: "Windows 10 / 11, toute édition", os: "windows", auto: false, allowKey: true },
];

function statusBadge(b: BaseImage) {
  switch (b.status) {
    case "ready":
      return <Badge tone="ok">Prête</Badge>;
    case "preparing":
      return <Badge tone="warn">{b.os === "windows" ? "Installation…" : "Préparation…"}</Badge>;
    case "failed":
      return <Badge tone="bad">Échec</Badge>;
    default:
      return <Badge tone="muted">Non préparée</Badge>;
  }
}

function readyLine(b: BaseImage): string {
  const parts = [fmtBytes(b.size_bytes), `préparée le ${fmtDate(b.prepared_at)}`, `${b.sessions_count} session(s)`];
  if (b.expires_at) parts.push(`expire le ${fmtDate(b.expires_at)}`);
  return parts.join(" · ");
}

/** Dernière capture de l'écran de la VM de préparation. */
function useScreen(baseId: string, active: boolean) {
  const [screen, setScreen] = useState<string | null>(null);
  useEffect(() => {
    if (!active) {
      setScreen(null);
      return;
    }
    const un = listen<{ base_id: string; image: string }>("prep-screen", (e) => {
      if (e.payload.base_id === baseId) setScreen(e.payload.image);
    });
    return () => {
      un.then((f) => f());
    };
  }, [baseId, active]);
  return screen;
}

function PreparingRow({ def, b, p, notify, openScreen }: { def: Def; b: BaseImage; p?: PrepProgress; notify: Notify; openScreen: () => void }) {
  const screen = useScreen(b.id, true);
  return (
    <div className="flex flex-wrap gap-5 rounded-xl border border-warn-dim bg-panel p-4">
      <button
        type="button"
        onClick={openScreen}
        title="Ouvrir l'écran dans Consoles"
        className="group relative flex aspect-[4/3] w-[280px] flex-none items-center justify-center overflow-hidden rounded-[10px] border border-line2 bg-black"
      >
        {screen ? (
          <img src={screen} alt="Écran de la VM de préparation" className="h-full w-full object-contain" />
        ) : (
          <span className="px-4 text-center text-xs text-muted">L'écran apparaîtra au démarrage de la VM</span>
        )}
        <span className="absolute inset-0 flex items-center justify-center bg-black/55 text-sm font-semibold opacity-0 group-hover:opacity-100">
          Ouvrir l'écran
        </span>
      </button>
      <div className="flex min-w-[300px] flex-1 flex-col gap-3">
        <div className="flex flex-wrap items-center gap-3">
          <div className="min-w-[200px] flex-1">
            <div className="font-semibold">{def.title}</div>
            <div className="mt-0.5 text-[12.5px] text-muted">{def.desc}</div>
          </div>
          {statusBadge(b)}
        </div>
        <div className="text-[13px] text-fg2">{p?.message ?? "Préparation en cours…"}</div>
        <ProgressBar value={p?.progress ?? -1} />
        <div className="mt-auto flex flex-wrap items-center justify-end gap-2">
          <Button size="sm" variant="primary" onClick={openScreen}>
            Suivre à l'écran
          </Button>
          <Button size="sm" variant="plain" onClick={() => api.cancelPrep(b.id).catch((e) => notify(errorText(e), "error"))}>
            Annuler
          </Button>
        </div>
      </div>
    </div>
  );
}

function ImageRow({
  def,
  b,
  notify,
  onStart,
  onChooseIso,
  onNewSession,
}: {
  def: Def;
  b: BaseImage;
  notify: Notify;
  onStart: () => void;
  onChooseIso: () => void;
  onNewSession: () => void;
}) {
  const idle = b.status === "missing" || b.status === "failed";
  const rebuildable = b.status === "ready" && b.sessions_count === 0;
  let primary: ReactNode = null;
  if (b.status === "ready") {
    primary = (
      <Button size="sm" variant="ghost" className="w-36" onClick={onNewSession}>
        Nouvelle session
      </Button>
    );
  } else if (idle) {
    primary = def.auto ? (
      <Button size="sm" variant="primary" className="w-36" onClick={onStart}>
        {b.status === "failed" ? "Réessayer" : "Préparer"}
      </Button>
    ) : (
      <Button size="sm" variant="ghost" className="w-36" onClick={onChooseIso}>
        Choisir l'ISO…
      </Button>
    );
  }
  const menu = [
    rebuildable && { label: "Reconstruire", onSelect: def.auto ? onStart : onChooseIso },
    def.auto && def.os === "windows" && (idle || rebuildable) && { label: "Utiliser une ISO déjà téléchargée…", onSelect: onChooseIso },
    !!def.page && { label: "Ouvrir la page Microsoft", onSelect: () => openUrl(def.page!).catch((e) => notify(errorText(e), "error")) },
    rebuildable && {
      label: "Supprimer l'image",
      danger: true,
      onSelect: () =>
        api
          .deleteBase(b.id)
          .then(() => notify(`${def.title} supprimée`))
          .catch((e) => notify(errorText(e), "error")),
    },
  ];
  const hasMenu = menu.some(Boolean);
  return (
    <div className="flex flex-col gap-2 rounded-xl border border-line bg-panel px-4 py-3">
      <div className="flex min-h-11 flex-wrap items-center gap-4">
        <div className="min-w-[260px] flex-1">
          <div className="font-semibold">{def.title}</div>
          <div className="mt-0.5 text-[12.5px] text-muted">{b.status === "ready" ? readyLine(b) : def.desc}</div>
        </div>
        {statusBadge(b)}
        {primary ?? <span className="w-36" />}
        {hasMenu ? <Menu label={`Plus d'actions pour ${def.title}`} items={menu} /> : <span className="w-9" />}
      </div>
      {b.status === "failed" && b.message && <div className="text-[13px] text-bad-soft">{b.message}</div>}
    </div>
  );
}

function IsoDialog({ def, notify, onClose, onStarted }: { def: Def; notify: Notify; onClose: () => void; onStarted: () => void }) {
  const [isoPath, setIsoPath] = useState("");
  const [isoUrl, setIsoUrl] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const browse = async () => {
    const r = await open({ multiple: false, directory: false, filters: [{ name: "Image ISO", extensions: ["iso"] }] });
    if (typeof r === "string") {
      setIsoPath(r);
      setIsoUrl("");
    }
  };
  const ready = !!isoPath || !!isoUrl.trim();
  const start = async () => {
    setBusy(true);
    try {
      await api.prepareWindows(def.id, {
        iso_path: isoPath || null,
        iso_url: isoPath ? null : isoUrl.trim() || null,
        product_key: key.trim() || null,
      });
      onClose();
      onStarted();
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal
      title={def.title}
      onClose={onClose}
      footer={
        <>
          {def.page && (
            <Button variant="plain" onClick={() => openUrl(def.page!).catch((e) => notify(errorText(e), "error"))}>
              Ouvrir la page Microsoft
            </Button>
          )}
          <span className="flex-1" />
          <Button onClick={onClose}>Annuler</Button>
          <Button variant="primary" disabled={!ready || busy} onClick={start}>
            {isoPath ? "Installer automatiquement" : "Télécharger et installer"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <p className="text-[13px] text-muted">
          L'installation est ensuite entièrement automatique et hors ligne (15 à 30 min). L'image obtenue est scellée en lecture seule.
        </p>
        {def.allowUrl && (
          <Field label="Lien de téléchargement de l'ISO" htmlFor="iso-url" hint="Copié depuis la page Microsoft (valable 24 h).">
            <input
              id="iso-url"
              className={`${inputClass} font-mono text-xs`}
              placeholder="https://…"
              value={isoUrl}
              disabled={!!isoPath}
              onChange={(e) => setIsoUrl(e.target.value)}
            />
          </Field>
        )}
        <Field label={def.allowUrl ? "…ou un fichier ISO déjà téléchargé" : "Fichier ISO"}>
          <div className="flex gap-2">
            <input readOnly aria-label="ISO choisie" className={`${inputClass} min-w-0 flex-1 font-mono text-xs`} placeholder="Aucun fichier choisi" value={isoPath} />
            <Button onClick={browse}>Parcourir…</Button>
          </div>
        </Field>
        {def.allowKey && (
          <Field label="Clé de produit (facultatif)" htmlFor="iso-key" hint="Sans clé : clé générique, Windows non activé mais sans limite de durée (filigrane).">
            <input
              id="iso-key"
              className={`${inputClass} font-mono text-xs`}
              placeholder="XXXXX-XXXXX-XXXXX-XXXXX-XXXXX"
              value={key}
              onChange={(e) => setKey(e.target.value)}
            />
          </Field>
        )}
      </div>
    </Modal>
  );
}

export function ImagesPage({
  host,
  bases,
  progress,
  notify,
  lang,
  openConsole,
  newSession,
}: {
  lang: string;
  openConsole: (id: string) => void;
  /** Ouvre la création d'une session sur cette image. */
  newSession: (baseId: string) => void;
  host: HostInfo;
  bases: BaseImage[];
  progress: Record<string, PrepProgress>;
  notify: Notify;
}) {
  const [isoFor, setIsoFor] = useState<Def | null>(null);
  const openScreen = (id: string) => openConsole(PREP_PREFIX + id);

  const start = (def: Def) => {
    const p = def.os === "linux" ? api.prepareLinux(def.id) : api.prepareWindows(def.id, { iso_path: null, iso_url: null, product_key: null });
    p.then(() => openScreen(def.id)).catch((e) => notify(errorText(e), "error"));
  };

  const rows = (defs: Def[]) =>
    defs.map((def) => {
      const b = bases.find((x) => x.id === def.id);
      if (!b) return null;
      return b.status === "preparing" ? (
        <PreparingRow key={def.id} def={def} b={b} p={progress[def.id]} notify={notify} openScreen={() => openScreen(def.id)} />
      ) : (
        <ImageRow
          key={def.id}
          def={def}
          b={b}
          notify={notify}
          onStart={() => start(def)}
          onChooseIso={() => setIsoFor(def)}
          onNewSession={() => newSession(def.id)}
        />
      );
    });

  return (
    <PageShell
      title="Images de base"
      subtitle="Préparées une seule fois, hors ligne. Chaque session en est un clone jetable."
      actions={
        <span className="text-[13px] text-muted">
          Stockées dans <span className="font-mono text-fg2">{host.data_dir || "…"}</span>
        </span>
      }
    >
      <div className="flex flex-col gap-6">
        {host.checked && host.accel === "tcg" && (
          <div className="rounded-xl border border-warn-dim bg-warn-bg px-4 py-3 text-[13px] text-warn">
            Accélération matérielle indisponible ({host.accel_detail || "repli logiciel"}) : les préparations seront 5 à 10 fois plus lentes.
            Activez WHPX depuis Paramètres → Relancer l'assistant.
          </div>
        )}
        <section aria-labelledby="h-lin" className="flex flex-col gap-2">
          <h2 id="h-lin" className="mb-1 text-[13px] font-semibold tracking-wide text-muted uppercase">
            Linux · prêt en moins d'une minute
          </h2>
          {rows(LINUX)}
        </section>
        <section aria-labelledby="h-win" className="flex flex-col gap-2">
          <h2 id="h-win" className="mb-1 text-[13px] font-semibold tracking-wide text-muted uppercase">
            Windows · installation automatique, 15 à 30 min
          </h2>
          {rows(WINDOWS)}
          <p className="mt-2 text-xs text-faint">
            Aucune ISO n'est livrée avec Phénix : chaque fichier vient des serveurs de Microsoft (langue {lang}) ou de votre disque.
          </p>
        </section>
      </div>
      {isoFor && <IsoDialog def={isoFor} notify={notify} onClose={() => setIsoFor(null)} onStarted={() => openScreen(isoFor.id)} />}
    </PageShell>
  );
}
