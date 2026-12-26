// Feature seam #2: La Biblioteca PoE 2 v1.0.1 Rules Inspector & One-Click .bak Filter Rollback.

export function renderLibraryPanel(container, facts) {
  if (!container) return;
  container.innerHTML = facts
    .map(
      (f) => `
      <div class="slot-row">
        <div><strong>[${f.domain.toUpperCase()}]</strong> <span class="status-pill FRESH">VERIFICADO</span></div>
        <div style="color:var(--ink-soft); margin-top:2px;">${f.rule}</div>
      </div>`
    )
    .join("");
}

export function wireRollbackButton(btn, onRollback) {
  if (!btn) return;
  btn.addEventListener("click", onRollback);
}
