import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { BaseImage, HostInfo, PrepProgress, QmpLogEntry, RamBudget, Session, Settings } from "./lib/types";
import { api, errorText } from "./lib/api";
import { Sidebar, type Page } from "./components/Sidebar";
import { SetupWizard } from "./components/SetupWizard";
import { SessionsPage } from "./pages/SessionsPage";
import { ImagesPage } from "./pages/ImagesPage";
import { SettingsPage } from "./pages/SettingsPage";
import { ConsolePage, PREP_PREFIX } from "./pages/ConsolePage";

interface Toast {
  id: number;
  text: string;
  tone: "ok" | "error";
}

const EMPTY_HOST: HostInfo = {
  os: "",
  qemu_path: null,
  qemu_version: null,
  qemu_img_path: null,
  qemu_img_version: null,
  qemu_bundled: false,
  accel: "tcg",
  accel_detail: "",
  total_ram_mb: 0,
  cpu_threads: 1,
  data_dir: "",
  free_disk_bytes: null,
  checked: false,
};

/** Fenêtre de console détachée : `index.html#console/<id>`. */
const DETACHED = window.location.hash.match(/^#console\/(.+)$/)?.[1] ?? null;

/** Fenêtre étroite : la barre latérale se réduit en rail d'icônes. */
function useNarrow() {
  const query = "(max-width: 1099px)";
  const [narrow, setNarrow] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const m = window.matchMedia(query);
    const on = () => setNarrow(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  return narrow;
}

export default function App() {
  const [page, setPage] = useState<Page | "console">("sessions");
  const [sessions, setSessions] = useState<Session[]>([]);
  const [bases, setBases] = useState<BaseImage[]>([]);
  const [host, setHost] = useState<HostInfo>(EMPTY_HOST);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [budget, setBudget] = useState<RamBudget | null>(null);
  const [log, setLog] = useState<QmpLogEntry[]>([]);
  const [progress, setProgress] = useState<Record<string, PrepProgress>>({});
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [consoles, setConsoles] = useState<string[]>([]);
  const [activeConsole, setActiveConsole] = useState<string | null>(null);
  const [setupOpen, setSetupOpen] = useState(false);
  /** Création de session demandée depuis la page Images (image présélectionnée). */
  const [newFor, setNewFor] = useState<string | null>(null);
  const narrow = useNarrow();

  const notify = useCallback((text: string, tone: "ok" | "error" = "ok") => {
    const id = Date.now() + Math.random();
    setToasts((t) => [...t, { id, text, tone }]);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), tone === "error" ? 9000 : 4000);
  }, []);

  const refreshBudget = useCallback(() => {
    api.ramBudget().then(setBudget).catch(() => {});
  }, []);

  // Chargement initial + abonnement aux événements du backend.
  useEffect(() => {
    api.sessions().then(setSessions).catch((e) => notify(errorText(e), "error"));
    api.bases().then(setBases).catch((e) => notify(errorText(e), "error"));
    api.hostInfo().then(setHost).catch(() => {});
    api
      .settings()
      .then((s) => {
        setSettings(s);
        if (!s.setup_done && !DETACHED) setSetupOpen(true);
      })
      .catch((e) => notify(errorText(e), "error"));
    api.qmpLog().then(setLog).catch(() => {});
    refreshBudget();

    const unsubs = [
      listen<Session[]>("sessions-changed", (e) => {
        setSessions(e.payload);
        refreshBudget();
      }),
      listen<BaseImage[]>("bases-changed", (e) => setBases(e.payload)),
      listen<HostInfo>("host-changed", (e) => {
        setHost(e.payload);
        refreshBudget();
      }),
      listen<QmpLogEntry>("qmp-log", (e) => setLog((l) => [e.payload, ...l].slice(0, 200))),
      listen<PrepProgress>("prep-progress", (e) => {
        setProgress((p) => ({ ...p, [e.payload.base_id]: e.payload }));
        if (DETACHED) return;
        if (e.payload.stage === "done" || e.payload.stage === "error") {
          // Fin de la préparation : l'onglet de son écran se ferme tout seul.
          const tab = PREP_PREFIX + e.payload.base_id;
          setConsoles((c) => {
            if (!c.includes(tab)) return c;
            const rest = c.filter((x) => x !== tab);
            setActiveConsole((a) => (a === tab ? (rest[rest.length - 1] ?? null) : a));
            if (rest.length === 0) setPage((p) => (p === "console" ? "images" : p));
            return rest;
          });
        }
        if (e.payload.stage === "done") notify("Image de base prête");
        if (e.payload.stage === "error") notify(e.payload.message, "error");
      }),
    ];
    return () => {
      unsubs.forEach((u) => u.then((f) => f()));
    };
  }, [notify, refreshBudget]);

  const refreshHost = async () => {
    try {
      setHost(await api.refreshHost());
      refreshBudget();
    } catch (e) {
      notify(errorText(e), "error");
    }
  };

  const openConsole = useCallback((id: string) => {
    setConsoles((c) => (c.includes(id) ? c : [...c, id]));
    setActiveConsole(id);
    setPage("console");
  }, []);

  const closeConsole = (id: string) => {
    const rest = consoles.filter((c) => c !== id);
    setConsoles(rest);
    if (activeConsole === id) setActiveConsole(rest[rest.length - 1] ?? null);
    if (rest.length === 0) setPage("sessions");
  };

  const toastLayer = (
    <div aria-live="polite" className="pointer-events-none fixed right-4 bottom-4 z-[60] flex w-[380px] max-w-[90vw] flex-col gap-2">
      {toasts.map((t) => (
        <div
          key={t.id}
          className={`pointer-events-auto rounded-[10px] border px-4 py-3 text-sm shadow-xl ${
            t.tone === "error" ? "border-bad-dim bg-bad-bg text-bad-soft" : "border-ok-dim bg-ok-bg text-ok"
          }`}
        >
          {t.text}
        </div>
      ))}
    </div>
  );

  // Fenêtre détachée : uniquement la console de la session.
  if (DETACHED) {
    return (
      <div className="flex h-full">
        <ConsolePage
          sessions={sessions}
          open={[DETACHED]}
          active={DETACHED}
          setActive={() => {}}
          close={() => {}}
          notify={notify}
          standalone
        />
        {toastLayer}
      </div>
    );
  }

  const online = sessions.filter((x) => x.status !== "stopped" && x.network_mode !== "offline" && x.link_up);
  const cutAll = async () => {
    try {
      const n = await api.cutAllInternet();
      notify(n === 0 ? "Aucune session n'avait Internet actif" : `Internet coupé pour ${n} session(s)`);
    } catch (e) {
      notify(errorText(e), "error");
    }
  };

  return (
    <div className="flex h-full overflow-hidden bg-bg">
      <Sidebar
        page={page === "console" ? "sessions" : page}
        setPage={setPage}
        host={host}
        budget={budget}
        consoles={consoles.length}
        openConsoles={() => setPage("console")}
        consoleActive={page === "console"}
        sessionsCount={sessions.length}
        preparing={bases.some((b) => b.status === "preparing")}
        canCut={online.length > 0}
        onCutAll={cutAll}
        onRefreshHost={refreshHost}
        rail={page === "console" || narrow}
      />
      {page === "console" ? (
        <ConsolePage
          sessions={sessions}
          bases={bases}
          progress={progress}
          open={consoles}
          active={activeConsole}
          setActive={setActiveConsole}
          close={closeConsole}
          notify={notify}
        />
      ) : !settings ? (
        <main className="flex-1 p-8 text-muted">Chargement…</main>
      ) : page === "sessions" ? (
        <SessionsPage
          key={newFor ?? "sessions"}
          sessions={sessions}
          bases={bases}
          settings={settings}
          host={host}
          budget={budget}
          log={log}
          notify={notify}
          goImages={() => setPage("images")}
          openConsole={openConsole}
          newFor={newFor}
          clearNewFor={() => setNewFor(null)}
        />
      ) : page === "images" ? (
        <ImagesPage
          host={host}
          bases={bases}
          progress={progress}
          notify={notify}
          lang={settings.windows_locale}
          openConsole={openConsole}
          newSession={(baseId) => {
            setNewFor(baseId);
            setPage("sessions");
          }}
        />
      ) : (
        <SettingsPage settings={settings} onSaved={setSettings} notify={notify} onRerunSetup={() => setSetupOpen(true)} />
      )}

      {setupOpen && settings && (
        <SetupWizard
          settings={settings}
          host={host}
          onHost={setHost}
          onDone={(s) => {
            setSettings(s);
            setSetupOpen(false);
            notify("Configuration enregistrée");
          }}
        />
      )}
      {toastLayer}
    </div>
  );
}
