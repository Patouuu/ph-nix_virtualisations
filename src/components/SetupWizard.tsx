import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { DriveInfo, HostInfo, Settings } from "../lib/types";
import { api, errorText } from "../lib/api";
import { fmtBytes } from "../lib/format";
import { Button, Icon } from "./ui";

const STEPS = ["Stockage des VM", "Options", "Moteur de virtualisation", "Terminé"];
const SEP = navigator.userAgent.includes("Windows") ? "\\" : "/";

/** Assistant de premier lancement : emplacement des VM, options, installation de QEMU / WHPX. */
export function SetupWizard({
  settings,
  host,
  onDone,
  onHost,
}: {
  settings: Settings;
  host: HostInfo;
  onDone: (s: Settings) => void;
  onHost: (h: HostInfo) => void;
}) {
  const [step, setStep] = useState(0);
  const [drives, setDrives] = useState<DriveInfo[]>([]);
  const [appDir, setAppDir] = useState("");
  const [storage, setStorage] = useState(settings.storage_dir);
  const [autostart, setAutostart] = useState(settings.autostart);
  const [tray, setTray] = useState(settings.tray);
  const [busy, setBusy] = useState<"" | "qemu" | "whpx" | "save">("");
  const [msg, setMsg] = useState<{ text: string; tone: "ok" | "error" } | null>(null);

  useEffect(() => {
    api.drives().then((d) => {
      setDrives(d);
      // Proposition par défaut : le plus grand disque non système, s'il existe.
      if (!settings.storage_dir) {
        const best = d.filter((x) => !x.system && !x.removable).sort((a, b) => b.free_bytes - a.free_bytes)[0];
        if (best) setStorage(`${best.mount.replace(/[\\/]+$/, "")}${SEP}Phenix`);
      }
    });
    api.storageDir().then(setAppDir).catch(() => {});
  }, [settings.storage_dir]);

  const effective = storage || appDir;
  const driveOf = (p: string) =>
    drives.filter((d) => p.toLowerCase().startsWith(d.mount.toLowerCase())).sort((a, b) => b.mount.length - a.mount.length)[0];
  const current = driveOf(effective);

  const act = async (kind: "qemu" | "whpx") => {
    setBusy(kind);
    setMsg(null);
    try {
      if (kind === "qemu") {
        const h = await api.installQemu();
        onHost(h);
        setMsg({ text: h.qemu_path ? "QEMU est installé." : "Installation terminée ; QEMU reste introuvable : redémarrez Phénix.", tone: h.qemu_path ? "ok" : "error" });
      } else {
        setMsg({ text: await api.enableWhpx(), tone: "ok" });
      }
    } catch (e) {
      setMsg({ text: errorText(e), tone: "error" });
    } finally {
      setBusy("");
    }
  };

  const finish = async () => {
    setBusy("save");
    try {
      const saved = await api.saveSettings({ ...settings, storage_dir: storage, autostart, tray, setup_done: true });
      onDone(saved);
    } catch (e) {
      setMsg({ text: errorText(e), tone: "error" });
      setBusy("");
    }
  };

  const choice = (selected: boolean) => `flex flex-col gap-2 rounded-[10px] border-2 bg-inset p-3.5 text-left ${selected ? "border-blue" : "border-line2"}`;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-deep/95 p-6">
      <section role="dialog" aria-labelledby="setup-title" className="flex h-[min(660px,100%)] w-full max-w-[980px] flex-col overflow-hidden rounded-xl border border-line2 bg-panel shadow-2xl">
        <div className="flex h-11 items-center gap-2.5 border-b border-line bg-side px-4">
          <Icon name="shield" size={18} className="text-ok" />
          <h1 id="setup-title" className="text-[13px] font-semibold">
            Bienvenue dans Phénix — configuration
          </h1>
        </div>
        <div className="flex min-h-0 flex-1">
          <ol aria-label="Étapes" className="flex w-[230px] flex-none flex-col gap-1.5 border-r border-line bg-inset px-4 py-6">
            {STEPS.map((label, i) => (
              <li key={label} className={`flex items-center gap-2.5 rounded-lg px-3 py-2.5 ${i === step ? "bg-sel font-semibold" : i < step ? "text-fg2" : "text-muted"}`}>
                <span
                  className={`flex h-6 w-6 flex-none items-center justify-center rounded-full border text-xs ${
                    i < step ? "border-ok-line bg-ok/15 text-ok" : i === step ? "border-blue bg-blue text-white" : "border-line2"
                  }`}
                >
                  {i < step ? "✓" : i + 1}
                </span>
                {label}
              </li>
            ))}
          </ol>

          <div className="flex min-w-0 flex-1 flex-col gap-4 overflow-auto px-8 py-7">
            {step === 0 && (
              <>
                <h2 className="text-xl font-bold">Où ranger les machines virtuelles ?</h2>
                <p className="text-muted">
                  Images mères, disques des sessions et ISO téléchargées. Prévoyez 30 à 80 Go par VM Windows. Modifiable ensuite, et
                  choisissable VM par VM.
                </p>
                <div className="grid grid-cols-[repeat(auto-fill,minmax(200px,1fr))] gap-3">
                  {drives.map((d) => {
                    const used = d.total_bytes ? 1 - d.free_bytes / d.total_bytes : 0;
                    return (
                      <button
                        key={d.mount}
                        type="button"
                        aria-pressed={current?.mount === d.mount}
                        onClick={() => setStorage(d.system ? "" : `${d.mount.replace(/[\\/]+$/, "")}${SEP}Phenix`)}
                        className={choice(current?.mount === d.mount)}
                      >
                        <div className="flex justify-between gap-2">
                          <span className="font-semibold">
                            {d.mount}
                            {d.name ? ` ${d.name}` : ""}
                          </span>
                          <span className={`text-xs ${d.system ? "text-warn" : d.removable ? "text-muted" : "text-ok"}`}>
                            {d.system ? "Système" : d.removable ? "Amovible" : "Recommandé"}
                          </span>
                        </div>
                        <div className="h-1.5 overflow-hidden rounded-full bg-line">
                          <div className={`h-full ${used > 0.85 ? "bg-bad-line" : used > 0.6 ? "bg-warn" : "bg-ok-line"}`} style={{ width: `${used * 100}%` }} />
                        </div>
                        <div className="text-xs text-muted">
                          {fmtBytes(d.free_bytes)} libres sur {fmtBytes(d.total_bytes)}
                        </div>
                      </button>
                    );
                  })}
                </div>
                <div className="flex flex-col gap-1.5">
                  <span className="font-semibold">Dossier de stockage</span>
                  <div className="flex gap-2">
                    <code className="flex min-h-11 flex-1 items-center rounded-lg border border-line2 bg-inset px-3 font-mono text-[13px] break-all">
                      {effective || "…"}
                    </code>
                    <Button
                      onClick={async () => {
                        const r = await open({ directory: true, multiple: false, title: "Dossier de stockage des VM" });
                        if (typeof r === "string") setStorage(r);
                      }}
                    >
                      Parcourir…
                    </Button>
                  </div>
                </div>
                {current?.system && current.free_bytes < 100e9 && (
                  <div role="alert" className="rounded-[10px] border border-warn-line bg-warn/10 px-3 py-2.5 text-warn">
                    Peu d'espace libre sur le disque système : une seule VM Windows pourrait le remplir.
                  </div>
                )}
              </>
            )}

            {step === 1 && (
              <>
                <h2 className="text-xl font-bold">Options</h2>
                {[
                  {
                    v: autostart,
                    set: setAutostart,
                    label: "Lancer Phénix au démarrage de l'ordinateur",
                    hint: "Démarre discrètement dans la zone de notification ; vos sessions restent arrêtées tant que vous ne les lancez pas.",
                  },
                  {
                    v: tray,
                    set: setTray,
                    label: "Garder Phénix dans la zone de notification",
                    hint: "Fermer la fenêtre ne coupe pas les VM en cours ; menu rapide « Couper Internet partout ».",
                  },
                ].map((o) => (
                  <label key={o.label} className="flex items-start gap-3 rounded-[10px] border border-line2 bg-inset px-3.5 py-3">
                    <input type="checkbox" className="mt-0.5 h-5 w-5 flex-none" checked={o.v} onChange={(e) => o.set(e.target.checked)} />
                    <span className="flex flex-col gap-1">
                      <span className="font-semibold">{o.label}</span>
                      <span className="text-[13px] text-muted">{o.hint}</span>
                    </span>
                  </label>
                ))}
              </>
            )}

            {step === 2 && (
              <>
                <h2 className="text-xl font-bold">Moteur de virtualisation</h2>
                <div className={`flex flex-wrap items-center gap-3 rounded-[10px] border bg-inset p-4 ${host.qemu_path ? "border-ok-dim" : "border-bad-dim"}`}>
                  <div className="min-w-[240px] flex-1">
                    <div className="font-semibold">QEMU</div>
                    <div className="text-[13px] text-muted">
                      {host.qemu_path
                        ? `${host.qemu_bundled ? "Fourni avec Phénix" : "Installé"} · version ${host.qemu_version ?? "?"}`
                        : "Absent — nécessaire pour faire tourner les VM."}
                    </div>
                  </div>
                  {!host.qemu_path && (
                    <Button variant="primary" disabled={busy !== ""} onClick={() => act("qemu")}>
                      {busy === "qemu" ? "Installation… (acceptez la demande Windows)" : "Installer QEMU"}
                    </Button>
                  )}
                </div>
                <div className={`flex flex-wrap items-center gap-3 rounded-[10px] border bg-inset p-4 ${host.accel !== "tcg" ? "border-ok-dim" : "border-warn-dim"}`}>
                  <div className="min-w-[240px] flex-1">
                    <div className="font-semibold">Accélération matérielle</div>
                    <div className="text-[13px] text-muted">
                      {host.accel !== "tcg"
                        ? `${host.accel.toUpperCase()} actif`
                        : host.os === "windows"
                          ? "Plateforme de l'hyperviseur Windows inactive : VM 5 à 10× plus lentes. Activation puis redémarrage du PC."
                          : host.accel_detail || "KVM indisponible"}
                    </div>
                  </div>
                  {host.accel === "tcg" && host.os === "windows" && (
                    <Button disabled={busy !== ""} onClick={() => act("whpx")}>
                      {busy === "whpx" ? "Activation…" : "Activer"}
                    </Button>
                  )}
                </div>
                <p className="text-xs text-muted">Vous pouvez aussi passer cette étape et installer QEMU plus tard depuis l'onglet « Images de base ».</p>
              </>
            )}

            {step === 3 && (
              <>
                <h2 className="text-xl font-bold">Tout est prêt</h2>
                <dl className="grid grid-cols-[200px_1fr] gap-x-4 gap-y-2.5">
                  <dt className="text-muted">Machines virtuelles</dt>
                  <dd className="font-mono text-[13px] break-all">{effective}</dd>
                  <dt className="text-muted">Démarrage automatique</dt>
                  <dd>{autostart ? "Oui" : "Non"}</dd>
                  <dt className="text-muted">Zone de notification</dt>
                  <dd>{tray ? "Oui" : "Non"}</dd>
                  <dt className="text-muted">QEMU</dt>
                  <dd className={host.qemu_path ? "text-ok" : "text-warn"}>{host.qemu_path ? (host.qemu_bundled ? "Fourni avec Phénix" : "Installé") : "À installer"}</dd>
                </dl>
                <p className="text-muted">Prochaine étape : préparer une image de base (Linux en 1 clic, Windows en installation automatique).</p>
              </>
            )}

            {msg && (
              <div role="alert" className={`rounded-[10px] border px-3.5 py-3 ${msg.tone === "error" ? "border-bad-line bg-bad/10 text-bad-soft" : "border-ok-line bg-ok/10 text-ok"}`}>
                {msg.text}
              </div>
            )}
          </div>
        </div>
        <div className="flex items-center gap-2.5 border-t border-line bg-side px-5 py-3.5">
          <span className="flex-1 text-xs text-faint">
            Étape {step + 1} sur {STEPS.length}
          </span>
          <Button variant="plain" disabled={step === 0 || busy !== ""} onClick={() => setStep(step - 1)}>
            Précédent
          </Button>
          {step < STEPS.length - 1 ? (
            <Button variant="primary" disabled={busy !== ""} onClick={() => setStep(step + 1)}>
              Suivant
            </Button>
          ) : (
            <Button variant="go" disabled={busy !== ""} onClick={finish}>
              Commencer
            </Button>
          )}
        </div>
      </section>
    </div>
  );
}
