import type { ReactNode } from "react";

/**
 * Mise en page d'un écran : en-tête et barres fixes, seul le corps défile
 * (et seulement s'il dépasse).
 */
export function PageShell({
  title,
  subtitle,
  actions,
  toolbar,
  footer,
  children,
}: {
  title: string;
  subtitle?: ReactNode;
  actions?: ReactNode;
  toolbar?: ReactNode;
  footer?: ReactNode;
  children: ReactNode;
}) {
  return (
    <main className="flex h-full min-w-0 flex-1 flex-col">
      <header className="flex flex-none flex-wrap items-center gap-4 border-b border-line px-8 pt-[22px] pb-[18px]">
        <div className="min-w-[240px] flex-1">
          <h1 className="text-[22px] font-bold">{title}</h1>
          {subtitle && <div className="mt-1 text-[13px] text-muted">{subtitle}</div>}
        </div>
        {actions}
      </header>
      {toolbar && <div className="flex flex-none flex-wrap items-center gap-2 border-b border-line px-8 py-3.5">{toolbar}</div>}
      <div className="min-h-0 flex-1 overflow-auto px-8 pt-5 pb-7">{children}</div>
      {footer && (
        <footer className="flex flex-none flex-wrap items-center gap-3 border-t border-line bg-side px-8 py-2.5 text-[12.5px] text-muted">
          {footer}
        </footer>
      )}
    </main>
  );
}
