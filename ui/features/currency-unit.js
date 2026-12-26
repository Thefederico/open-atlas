// Feature seam #1: Triple-Currency Unit Switcher (EX / CH / DIV) for Time Machine.
// Preserves NULL != 0 strictly: null or missing/non-positive rate maps to null, never 0 or negative.

export function convertSeriesUnit(points, unit, rates) {
  const rawDiv = rates?.divine_in_exalted;
  const rawCh = rates?.chaos_in_exalted;
  const divInEx = typeof rawDiv === "number" && Number.isFinite(rawDiv) && rawDiv > 0 ? rawDiv : null;
  const chInEx = typeof rawCh === "number" && Number.isFinite(rawCh) && rawCh > 0 ? rawCh : null;

  return points.map((p) => {
    if (p.median_exalted === null || p.median_exalted === undefined) {
      return { ...p, display_value: null, display_mad: null };
    }
    let divisor = 1;
    if (unit === "CH") {
      if (!chInEx) return { ...p, display_value: null, display_mad: null };
      divisor = chInEx;
    } else if (unit === "DIV") {
      if (!divInEx) return { ...p, display_value: null, display_mad: null };
      divisor = divInEx;
    }
    return {
      ...p,
      display_value: Number((p.median_exalted / divisor).toFixed(unit === "DIV" ? 3 : 1)),
      display_mad:
        p.mad_exalted !== null && p.mad_exalted !== undefined
          ? Number((p.mad_exalted / divisor).toFixed(unit === "DIV" ? 3 : 1))
          : null,
    };
  });
}

export function mountUnitSwitcher(container, onUnitChange) {
  if (!container) return;
  container.innerHTML = ["EX", "CH", "DIV"]
    .map(
      (u, idx) =>
        `<button type="button" class="mode-link ${idx === 0 ? "active" : ""}" data-tm-unit="${u}">${u}</button>`
    )
    .join("");
  container.querySelectorAll("[data-tm-unit]").forEach((btn) => {
    btn.addEventListener("click", () => {
      container.querySelectorAll("[data-tm-unit]").forEach((b) => b.classList.toggle("active", b === btn));
      onUnitChange(btn.dataset.tmUnit);
    });
  });
}
