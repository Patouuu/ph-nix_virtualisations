import { useEffect, useRef, useState } from "react";
import RFB from "@novnc/novnc";
import { errorText } from "../lib/api";
import type { ConsoleInfo } from "../lib/types";

export interface ConsoleHandle {
  ctrlAltDel: () => void;
  fullscreen: () => void;
}

type Phase = "connecting" | "connected" | "error";

/**
 * Écran de la VM : client VNC (noVNC) relié au WebSocket local de QEMU,
 * protégé par un mot de passe aléatoire propre à chaque démarrage.
 */
export function ConsoleView({
  id,
  label,
  running,
  fetchInfo,
  waiting = "Connexion à l'écran de la VM…",
  stoppedText = "La session est arrêtée.",
  retryOnError = false,
  fit,
  onReady,
}: {
  /** Identifiant de l'écran (session ou préparation). */
  id: string;
  label: string;
  running: boolean;
  fetchInfo: () => Promise<ConsoleInfo>;
  waiting?: string;
  stoppedText?: string;
  /** Réessayer quand l'écran n'est pas encore disponible (VM de préparation qui redémarre). */
  retryOnError?: boolean;
  fit: boolean;
  onReady?: (h: ConsoleHandle) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const rfb = useRef<RFB | null>(null);
  const [phase, setPhase] = useState<Phase>("connecting");
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!running || !box.current) return;
    let cancelled = false;
    let retry: ReturnType<typeof setTimeout> | undefined;
    setPhase("connecting");
    fetchInfo()
      .then((info) => {
        if (cancelled || !box.current) return;
        const r = new RFB(box.current, `ws://127.0.0.1:${info.ws_port}`, { credentials: { password: info.password } });
        r.scaleViewport = fit;
        r.clipViewport = !fit;
        r.resizeSession = false;
        r.focusOnClick = true;
        r.background = "#06080c";
        r.addEventListener("connect", () => {
          setPhase("connected");
          r.focus();
        });
        r.addEventListener("credentialsrequired", () => r.sendCredentials({ password: info.password }));
        r.addEventListener("disconnect", () => {
          rfb.current = null;
          if (cancelled) return;
          // QEMU redémarre l'écran (reboot de l'invité…) : nouvelle tentative.
          setPhase("connecting");
          retry = setTimeout(() => setAttempt((a) => a + 1), 1500);
        });
        rfb.current = r;
      })
      .catch((e) => {
        if (cancelled) return;
        if (retryOnError) {
          setPhase("connecting");
          retry = setTimeout(() => setAttempt((a) => a + 1), 2000);
          return;
        }
        setPhase("error");
        setError(errorText(e));
      });
    return () => {
      cancelled = true;
      if (retry) clearTimeout(retry);
      rfb.current?.disconnect();
      rfb.current = null;
    };
  }, [id, running, attempt]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (rfb.current) {
      rfb.current.scaleViewport = fit;
      rfb.current.clipViewport = !fit;
    }
  }, [fit]);

  useEffect(() => {
    onReady?.({
      ctrlAltDel: () => rfb.current?.sendCtrlAltDel(),
      fullscreen: () => box.current?.requestFullscreen().catch(() => {}),
    });
  }, [onReady]);

  return (
    <div className="relative flex h-full min-h-0 w-full flex-1 bg-deep">
      <div ref={box} aria-label={`Écran de ${label}`} className="h-full w-full overflow-auto" />
      {!running && <Overlay text={stoppedText} />}
      {running && phase === "connecting" && <Overlay text={waiting} />}
      {running && phase === "error" && <Overlay text={error} tone="error" />}
    </div>
  );
}

function Overlay({ text, tone }: { text: string; tone?: "error" }) {
  return (
    <div className="absolute inset-0 flex items-center justify-center p-8">
      <div className={`max-w-lg rounded-xl border px-5 py-4 text-center ${tone === "error" ? "border-bad-line bg-bad/10 text-bad-soft" : "border-line bg-panel text-muted"}`}>
        {text}
      </div>
    </div>
  );
}
