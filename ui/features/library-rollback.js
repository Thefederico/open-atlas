// Feature seam #2: La Biblioteca PoE 2 v1.0.1 Rules Inspector & One-Click .bak Filter Rollback.

function esc(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

export function renderLibraryPanel(container, facts) {
  if (!container) return;
  container.innerHTML = facts
    .map(
      (f) => `
      <div class="quiet-row">
        <strong>${esc(f.domain)}</strong> — ${esc(f.rule)}
      </div>`
    )
    .join("");
}

export function wireRollbackButton(btn, onRollback) {
  if (!btn) return;
  btn.addEventListener("click", onRollback);
}
