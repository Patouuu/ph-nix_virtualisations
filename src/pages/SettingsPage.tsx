import { PageShell } from "../components/PageShell";
import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { NetworkMode, Settings } from "../lib/types";
import { api, errorText } from "../lib/api";
import { Button, Field, inputClass } from "../components/ui";

export function SettingsPage({
  settings,
  onSaved,
  notify,
  onRerunSetup,
}: {
  settings: Settings;
  onSaved: (s: Settings) => void;
  notify: (text: string, tone?: "ok" | "error") => void;
  onRerunSetup: () => void;
}) {
  const [appDir, setAppDir] = useState("");
  useEffect(() => {
    api.storageDir().then(setAppDir).catch(() => {});
  }, [settings.storage_dir]);
  const [s, setS] = useState(settings);
  const [busy, setBusy] = useState(false);
  useEffect(() => setS(settings), [settings]);
  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => setS((p) => ({ ...p, [k]: v }));
  const num = (v: string) => Math.max(0, Math.floor(Number(v) || 0));

  const save = async () => {
    setBusy(true);
    try {
      const saved = await api.saveSettings(s);
      onSaved(saved);
      notify("Paramètres enregistrés");
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <PageShell
      title="Paramètres"
      subtitle="Valeurs par défaut des nouvelles sessions, stockage et démarrage"
      actions={
        <>
          <Button variant="plain" onClick={onRerunSetup}>
            Relancer l'assistant
          </Button>
          <Button variant="primary" disabled={busy} onClick={save}>
            Enregistrer
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5">

      <section className="flex max-w-3xl flex-col gap-5 rounded-xl border border-line bg-panel p-5">
        <h2 className="text-base font-semibold">Stockage</h2>
        <Field
          label="Dossier des machines virtuelles"
          hint="Images mères, ISO téléchargées et disques des nouvelles sessions. Les sessions et images existantes restent où elles sont."
        >
          <div className="flex gap-2">
            <code className="flex min-h-11 flex-1 items-center rounded-lg border border-line2 bg-inset px-3 font-mono text-[13px] break-all">
              {s.storage_dir || appDir || "Dossier de l'application"}
            </code>
            <Button
              onClick={async () => {
                const r = await open({ directory: true, multiple: false, title: "Dossier de stockage des VM" });
                if (typeof r === "string") set("storage_dir", r);
              }}
            >
              Parcourir…
            </Button>
            {s.storage_dir && (
              <Button variant="plain" onClick={() => set("storage_dir", "")}>
                Par défaut
              </Button>
            )}
          </div>
        </Field>
      </section>

      <section className="flex max-w-3xl flex-col gap-4 rounded-xl border border-line bg-panel p-5">
        <h2 className="text-base font-semibold">Démarrage</h2>
        <label className="flex items-center gap-2.5">
          <input type="checkbox" className="h-5 w-5" checked={s.autostart} onChange={(e) => set("autostart", e.target.checked)} />
          Lancer Phénix au démarrage de l'ordinateur (réduit dans la zone de notification)
        </label>
        <label className="flex items-center gap-2.5">
          <input type="checkbox" className="h-5 w-5" checked={s.tray} onChange={(e) => set("tray", e.target.checked)} />
          Fermer la fenêtre range Phénix dans la zone de notification (les VM continuent)
        </label>
      </section>

      <section className="flex max-w-3xl flex-col gap-5 rounded-xl border border-line bg-panel p-5">
        <h2 className="text-base font-semibold">Valeurs par défaut des nouvelles sessions</h2>
        <div className="grid grid-cols-2 gap-4">
          <Field label="RAM par défaut (Mo)" htmlFor="g-ram">
            <input id="g-ram" className={`${inputClass} font-mono`} inputMode="numeric" value={s.default_ram_mb} onChange={(e) => set("default_ram_mb", num(e.target.value))} />
          </Field>
          <Field label="vCPU par défaut" htmlFor="g-cpu">
            <input id="g-cpu" className={`${inputClass} font-mono`} inputMode="numeric" value={s.default_vcpu} onChange={(e) => set("default_vcpu", num(e.target.value))} />
          </Field>
          <Field label="Réseau par défaut" htmlFor="g-net" hint="lan_approved n'est jamais proposé par défaut : il s'active session par session.">
            <select id="g-net" className={`${inputClass} font-mono`} value={s.default_network_mode} onChange={(e) => set("default_network_mode", e.target.value as NetworkMode)}>
              <option value="internet_only">internet_only</option>
              <option value="offline">offline</option>
            </select>
          </Field>
          <Field label="Réserve RAM hôte (Mo)" htmlFor="g-res" hint="Jamais allouée aux VM (garde-fou).">
            <input id="g-res" className={`${inputClass} font-mono`} inputMode="numeric" value={s.host_reserve_mb} onChange={(e) => set("host_reserve_mb", num(e.target.value))} />
          </Field>
        </div>
        <label className="flex items-center gap-2.5">
          <input type="checkbox" className="h-5 w-5" checked={s.shutdown_on_exit} onChange={(e) => set("shutdown_on_exit", e.target.checked)} />
          Arrêt ACPI des VM à la fermeture de Phénix
        </label>
      </section>

      <section className="flex max-w-3xl flex-col gap-5 rounded-xl border border-line bg-panel p-5">
        <h2 className="text-base font-semibold">QEMU</h2>
        <Field label="Dossier de QEMU" htmlFor="q-dir" hint="Vide = détection automatique (PATH, C:\Program Files\qemu, /usr/bin).">
          <input id="q-dir" className={`${inputClass} font-mono text-[13px]`} placeholder="C:\Program Files\qemu" value={s.qemu_dir} onChange={(e) => set("qemu_dir", e.target.value)} />
        </Field>
        <div className="grid grid-cols-2 gap-4">
          <Field label="Affichage des VM" htmlFor="q-disp" hint="Pris en compte au prochain démarrage de chaque session.">
            <select id="q-disp" className={inputClass} value={s.display} onChange={(e) => set("display", e.target.value)}>
              <option value="integrated">Console intégrée à Phénix</option>
              <option value="gtk">Fenêtre QEMU (GTK)</option>
              <option value="sdl">Fenêtre QEMU (SDL)</option>
            </select>
          </Field>
          <Field label="Modèle de CPU invité" htmlFor="q-cpu" hint="Vide = host avec KVM, max sinon.">
            <input id="q-cpu" className={`${inputClass} font-mono`} placeholder="auto" value={s.cpu_model} onChange={(e) => set("cpu_model", e.target.value)} />
          </Field>
        </div>
      </section>

      <section className="flex max-w-3xl flex-col gap-5 rounded-xl border border-line bg-panel p-5">
        <h2 className="text-base font-semibold">Comptes et langue des images préparées</h2>
        <div className="grid grid-cols-2 gap-4">
          <Field label="Utilisateur invité" htmlFor="u-name">
            <input id="u-name" className={`${inputClass} font-mono`} value={s.guest_user} onChange={(e) => set("guest_user", e.target.value)} />
          </Field>
          <Field label="Mot de passe invité" htmlFor="u-pw" hint="Utilisé par cloud-init (Linux) et autounattend (Windows).">
            <input id="u-pw" className={`${inputClass} font-mono`} value={s.guest_password} onChange={(e) => set("guest_password", e.target.value)} />
          </Field>
          <Field label="Langue Windows" htmlFor="w-lang" hint="Doit correspondre à la langue de l'ISO (ex. fr-FR, en-US).">
            <input id="w-lang" className={`${inputClass} font-mono`} value={s.windows_locale} onChange={(e) => set("windows_locale", e.target.value)} />
          </Field>
          <Field label="Clavier Windows" htmlFor="w-kb" hint="040c:0000040c = AZERTY français.">
            <input id="w-kb" className={`${inputClass} font-mono`} value={s.windows_input_locale} onChange={(e) => set("windows_input_locale", e.target.value)} />
          </Field>
          <Field label="Fuseau horaire Windows" htmlFor="w-tz">
            <input id="w-tz" className={`${inputClass} font-mono`} value={s.windows_timezone} onChange={(e) => set("windows_timezone", e.target.value)} />
          </Field>
        </div>
      </section>
      </div>
    </PageShell>
  );
}
