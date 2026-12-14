import type { NetworkMode, Session } from "./types";

const nf = new Intl.NumberFormat("fr-FR");

export const fmtMb = (mb: number) => `${nf.format(mb)} Mo`;
export const fmtGbFromMb = (mb: number) => `${(mb / 1024).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Go`;

export function fmtBytes(b: number | null | undefined): string {
  if (!b) return "0 o";
  const units = ["o", "Ko", "Mo", "Go", "To"];
  let v = b;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toLocaleString("fr-FR", { maximumFractionDigits: v < 10 && i > 0 ? 1 : 0 })} ${units[i]}`;
}

export function fmtDate(iso: string | null): string {
  if (!iso) return "—";
  return new Date(iso).toLocaleDateString("fr-FR");
}

export function fmtTime(iso: string): string {
  return new Date(iso).toLocaleTimeString("fr-FR");
}

export function fmtAgo(iso: string | null): string {
  if (!iso) return "jamais ouverte";
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  if (s < 60) return "à l'instant";
  if (s < 3600) return `il y a ${Math.floor(s / 60)} min`;
  if (s < 86400) return `il y a ${Math.floor(s / 3600)} h`;
  const d = Math.floor(s / 86400);
  return d === 1 ? "hier" : `il y a ${d} j`;
}

export type NetState = "iso" | "inet" | "lan";

export function netState(s: Pick<Session, "network_mode" | "link_up">): NetState {
  if (s.network_mode === "offline" || !s.link_up) return "iso";
  return s.network_mode === "lan_approved" ? "lan" : "inet";
}

export const NET_STYLE: Record<NetState, { label: string; text: string; border: string; bg: string }> = {
  iso: { label: "Hors ligne / Isolé", text: "text-ok", border: "border-ok-dim", bg: "bg-ok/5" },
  inet: { label: "Internet actif (LAN bloqué)", text: "text-warn", border: "border-warn-dim", bg: "bg-warn/5" },
  lan: { label: "LAN autorisé", text: "text-bad", border: "border-bad-dim", bg: "bg-bad/5" },
};

export const MODE_LABEL: Record<NetworkMode, string> = {
  offline: "offline",
  internet_only: "internet_only",
  lan_approved: "lan_approved",
};
