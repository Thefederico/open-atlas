# Open Atlas — Reglas del Proyecto

## Navegación y Verificación Dual-Graph (`CodeGraph` + `GitNexus`)

Este proyecto combina **dos exploradores de grafos complementarios** para reducir al máximo el consumo de tokens, evitar lecturas ciegas del repositorio y detectar *breaking changes* antes de integrar cambios.

| Fase | Herramienta | Cuándo usarla | Propósito principal |
| :--- | :--- | :--- | :--- |
| **Pre-Build (Contexto)** | **CodeGraph** (`codegraph_explore`) | Antes de diseñar o editar código | Exploración en *1-shot* de símbolos, relaciones y fragmentos literales con números de línea (`// L..L`). |
| **Post-Build (Auditoría)** | **GitNexus** (`detect_changes`, `impact`) | Antes de cerrar la tarea o abrir PR | Auditoría AST del `git diff` contra la rama base para medir radio de impacto (*blast radius*) y detectar rupturas de contratos. |

### 1. Flujo de Trabajo Obligatorio (Pre-Build → Build → Post-Build)

1. **Curaduría de contexto (*Pre-Build* con CodeGraph):**
   - Antes de abrir archivos completos, consulta `codegraph_explore` con los símbolos, módulos o la descripción de la tarea.
   - Extrae únicamente las firmas relevantes, dependencias directas y fragmentos literales con rango de líneas (`start..end`).
   - Acota el conjunto mínimo de archivos permitidos para la tarea (`scope_files`) y no leas fuera de ese alcance salvo que aparezca una dependencia real.

2. **Análisis de impacto previo cuando hay riesgo (*Blast Radius* con GitNexus):**
   - Si vas a modificar una función, tipo, interfaz, endpoint o esquema compartido, ejecuta `impact` (dirección `upstream`) en GitNexus para identificar todos los *callers* y consumidores afectados antes de cambiar la firma.

3. **Implementación acotada (*Build*):**
   - Edita estrictamente los archivos dentro del alcance definido.
   - Si durante la implementación descubres que necesitas tocar archivos adicionales fuera del alcance, detente y reevalúa el impacto con CodeGraph/GitNexus antes de continuar.

4. **Verificación AST del diff (*Post-Build* con GitNexus):**
   - Una vez implementados los cambios y pasados los tests, ejecuta `detect_changes` en GitNexus sobre el diff frente a la rama base (p. ej. `develop` o `main`).
   - Verifica si se modificaron firmas públicas (`pub fn`, `export`, `struct`, `enum`, `trait`, interfaces, APIs o esquemas de base de datos).
   - Para cada símbolo público modificado con impacto potencial, ejecuta `impact` para confirmar que ningún *caller* queda roto.

5. **Escalado a revisión humana (*Human Gate*):**
   - Detén la integración automática y pide aprobación explícita si el análisis de GitNexus detecta:
     - Ruptura de contratos o firmas públicas consumidas por otros módulos.
     - Cambios en esquemas de base de datos, migraciones o contratos de API.
     - Alto *fan-out* / radio de impacto transversal (p. ej., `>= 4` módulos o consumidores afectados).

### 2. Política Zero-Grep (Ahorro de Tokens)

- **Prohibido** lanzar búsquedas globales recursivas (`grep -R`, `rg`, `find .`, `git grep`) para localizar símbolos o *callers* que ya estén indexados en el grafo.
- Usa siempre **CodeGraph** para descubrir dónde vive y cómo se conecta el código, y **GitNexus** para rastrear impacto y cambios en el diff.
- Solo se permite búsqueda textual puntual si el símbolo es un literal de texto/configuración no cubierto por el AST o si ambos grafos no están disponibles.

### 3. Regla de Separación de Responsabilidades

- **No uses GitNexus para volcar contexto masivo antes de programar**; su fortaleza es el grafo de impacto, el seguimiento de *callers* y la auditoría del `git diff`.
- **No uses CodeGraph como único gate de QA**; su fortaleza es la exploración rápida *1-shot* y el recorte preciso de contexto antes de editar.
- En combinación: **CodeGraph responde "¿qué necesito leer?"** y **GitNexus responde "¿qué podría romper mi cambio?"**.

### 4. Degradación Elegante (*Fallback Offline*)

Si alguno de los servidores MCP o CLIs de grafo no está disponible o el índice está desactualizado:
1. Repórtalo explícitamente antes de continuar (no inventes resultados ni finjas una auditoría aprobada).
2. Degrada de forma controlada a:
   - Lecturas puntuales por rango de líneas o escaneo AST estructural para *Pre-Build*.
   - `git diff <base>...HEAD` + inspección manual de firmas públicas y tests completos para *Post-Build*.

### 5. Comandos y Aliases de Mantenimiento de Índices

| Alias | Comando subyacente | Uso |
| :--- | :--- | :--- |
| `cg-init` | `codegraph init` | Inicializar el índice de CodeGraph en el repo. |
| `cg-sync` | `codegraph sync` | Sincronización incremental de CodeGraph. |
| `cg-rebuild` | `codegraph index` | Reindexado completo de CodeGraph. |
| `cg-status` | `codegraph status` | Estado del índice de CodeGraph. |
| `gn-sync` | `gitnexus analyze` | Sincronización incremental de GitNexus. |
| `gn-rebuild` | `gitnexus analyze --force` | Reindexado completo de GitNexus. |
| `gn-status` | `gitnexus status` | Estado del índice de GitNexus. |
| `graphs-sync` | `codegraph sync && gitnexus analyze` | Sincronización incremental de ambos grafos. |
| `graphs-rebuild` | `codegraph index && gitnexus analyze --force` | Reindexado completo de ambos grafos. |
| `graphs-status` | `codegraph status; echo "---"; gitnexus status` | Estado de ambos grafos. |

> En shells no interactivas de agente (donde los aliases de `zsh` pueden no expandirse), ejecuta directamente los comandos subyacentes (p. ej. `codegraph sync && gitnexus analyze`) para actualizar un índice desactualizado antes de degradar a *Fallback Offline*.

<!-- gitnexus:start -->
# GitNexus — Code Intelligence

This project is indexed by GitNexus as **open-atlas** (992 symbols, 2662 relationships, 77 execution flows).

> Index stale? Run `node .gitnexus/run.cjs analyze --index-only` from the project root — it auto-selects an available runner. No `.gitnexus/run.cjs` yet? Bootstrap with `npx`, `bunx`, or `pnpm dlx` — e.g. `bunx gitnexus@latest analyze` (npm 11 npx crash; #1939).

## Always Do

- **MUST run impact before editing.** Use `impact({target: "symbolName", direction: "upstream"})` or `node .gitnexus/run.cjs impact "symbolName" --direction upstream --repo .`; report callers, processes, and risk. Never substitute grep for graph analysis.
- **MUST analyze graph changes before committing.** Use `detect_changes({scope: "all"})` (MCP) or `node .gitnexus/run.cjs detect-changes --scope all --repo .` (CLI fallback). `partial: true` or `truncated: true` is not a clean check — a zero means unseen, not unaffected; re-run it. For regression review: `detect_changes({scope: "compare", base_ref: "main"})` or `node .gitnexus/run.cjs detect-changes --scope compare --base-ref "main" --repo .`.
- MUST warn on HIGH/CRITICAL `risk` pre-edit; never use `riskSharedAxes` to waive a HIGH/CRITICAL `risk` warning. Compare File/symbol: MCP File omits axes; Graph-RAG expands File.
- **MUST treat `risk: UNKNOWN` as unresolved, not as low.** An empty caller set is not evidence the symbol is unused — it can also mean the callers are not resolvable by the index (plain-object property access, dynamic dispatch, cross-language calls). `impact` pairs `UNKNOWN` with a `riskNote` saying so. Confirm with a text search before treating the symbol as safe to change or delete; do not proceed on the strength of a zero.
- **MUST use `query({search_query: "concept"})` for concepts/flows, `context({name: "symbolName"})` for a named symbol, or `impact` for blast radius, on read-only callers, dependencies, imports, or execution flow.** Graph first; text search only for empty/`UNKNOWN`/literals.
- For security review, `explain({target: "fileOrSymbol"})` lists taint findings (source→sink flows; needs `analyze --pdg`).

## Never Do

- NEVER edit a function, class, or method before MCP/CLI impact analysis.
- NEVER ignore HIGH or CRITICAL risk warnings from impact analysis, and never read `UNKNOWN` as an all-clear — it means the walk could not answer, which is the one verdict that requires confirming by other means.
- NEVER rename symbols with find-and-replace — use `rename` which understands the call graph.
- NEVER commit before MCP/CLI graph change analysis.

## Resources

| Resource | Use for |
| --- | --- |
| `gitnexus://repo/open-atlas/context` | Codebase overview, check index freshness |
| `gitnexus://repo/open-atlas/clusters` | All functional areas |
| `gitnexus://repo/open-atlas/processes` | All execution flows |
| `gitnexus://repo/open-atlas/process/{name}` | Step-by-step execution trace |

## CLI

| Task | Read this skill file |
| --- | --- |
| Understand architecture / "How does X work?" | `.claude/skills/gitnexus-exploring/SKILL.md` |
| Blast radius / "What breaks if I change X?" | `.claude/skills/gitnexus-impact-analysis/SKILL.md` |
| Trace bugs / "Why is X failing?" | `.claude/skills/gitnexus-debugging/SKILL.md` |
| Rename / extract / split / refactor | `.claude/skills/gitnexus-refactoring/SKILL.md` |
| Tools, resources, schema reference | `.claude/skills/gitnexus-guide/SKILL.md` |
| Index, status, clean, wiki CLI commands | `.claude/skills/gitnexus-cli/SKILL.md` |

<!-- gitnexus:end -->
