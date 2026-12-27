# Prompts de Investigación y Arquitectura Multi-Agente (PoE 2 + Strands Agents)

Usa estos dos prompts en orden secuencial:

1. **Prompt 1 (Deep Research):** ejecútalo primero en una herramienta con búsqueda web / *Deep Research* para construir una base de conocimiento verificada y actualizada de **Path of Exile 2** (sin contaminación de PoE 1).
2. **Prompt 2 (Arquitectura Strands Agents):** pega la salida del Prompt 1 donde dice `{{PEGAR_AQUI_SALIDA_DEEP_RESEARCH}}` para generar los subagentes, reglas de delegación mutua y código base en [Strands Agents](https://github.com/strands-agents).

---

## Prompt 1 — Deep Research Verificado de Path of Exile 2

```markdown
Eres un Investigador Experto en **Path of Exile 2 (PoE 2)** encargado de producir una **Base de Conocimiento Técnica y Económica Verificada** que luego alimentará a un sistema de subagentes especializados.

Tu único objetivo en esta fase es **investigar, verificar y estructurar datos reales del juego**, sin diseñar código ni agentes todavía.

---

### Reglas Obligatorias de Investigación

1. **Separación estricta PoE 2 vs PoE 1:**
   - Verifica que cada mecánica, gema, sistema de Spirit, sockets en interfaz de habilidades, frascos, defensas, Atlas, Gold, Currency Exchange y endpoints correspondan exclusivamente a **Path of Exile 2** en su parche y liga vigente.
   - Si una característica cambió en el último parche o sigue en acceso anticipado, indica la versión del parche y fecha exacta.
2. **Cero datos inventados (`NULL != 0`):**
   - Si un dato numérico, fórmula o rango de mercado no puede verificarse con fuentes confiables actuales, márcalo explícitamente como `NO_VERIFICADO` o `SIN_DATOS`. Nunca rellenes huecos con estimaciones disfrazadas de hechos ni uses información vieja de PoE 1.
3. **Fuentes y evidencia:**
   - Cita fuente (wiki oficial/actualizada de PoE 2, patch notes oficiales de Grinding Gear Games, poe2db, Developer Docs de GGG, etc.) y fecha/parche en cada sección.
4. **Restricciones oficiales de plataforma (`realm=poe2`):**
   - Documenta exactamente qué expone hoy la API oficial de GGG para PoE 2 (`account:profile`, `account:leagues`, `account:characters` solo equipo equipado/gemas/pasivas, `account:item_filter`, Currency Exchange público) y qué NO existe (p. ej. no hay `account:stashes`, y las Developer Docs exigen máximo 1 lectura de pantalla/portapapeles por pulsación manual de tecla).

---

### Dominios Obligatorios a Investigar (6 Áreas + Filtros)

#### 1. Clases, Ascendencias y Mecánicas Base
- Clases y ascendencias activas actualmente en PoE 2, arquetipos principales y recursos clave (Life, Energy Shield, Mana, **Spirit**, Honour/Resolve donde aplique).
- Funcionamiento vigente de defensas: Armour, Evasion, Energy Shield, Block, Evasion/Dodge Roll, cap de resistencias elementales y Caos, y penalizaciones acumuladas por progreso de campaña/endgame.
- Sistema actual de gemas activas y de soporte (cantidad de sockets de soporte, requisitos de atributos, uncut gems, Spirit reservations).

#### 2. Early Game (Campaña, Actos 1–3 / Cruel y Leveo)
- Curva real de poder sin presupuesto: qué stats priorizar acto por acto (arma física vs elemental/caster, velocidad en botas, vida, resistencias críticas por jefe).
- Economía temprana: uso eficiente de vendedores, desencantado, Gold/gambling, orbes básicos y cuándo NO gastar divisas raras.
- Señales de bloqueo típico durante la campaña y reglas mínimas recomendadas para un **filtro de botín de leveo**.

#### 3. Mid Game (Transición a Mapas y Atlas Temprano)
- Qué cambia exactamente al entrar a mapas (penalización final de resistencias, importancia de Caos positivo, ajuste de Spirit y defensas).
- Matriz de **costo/impacto** para presupuesto bajo y medio (qué ranura de equipo priorizar primero con 5–50 Exalted Orbs).
- Progresión del Atlas temprano, sostenibilidad de Waystones y estrategias rentables de bajo riesgo.

#### 4. Endgame (Mapas T15+, Pinnacle Bosses, Juicing y Crafting Avanzado)
- Vectores de escalado multiplicativo por arquetipo (crítico, DoT, minions, attribute/stat stacking).
- Mecánicas de endgame y sus recompensas clave (Breach, Ritual, Delirium, Expedition, Waystones corruptas, Pinnacle bosses).
- Crafting y optimización avanzada en PoE 2 (Essences, Omens, Runes, Soul Cores, Corrupción) con riesgos de pérdida de inversión.

#### 5. Objetos, Bases, Únicos y Tasación (Itemization)
- Tabla de **item level (`ilvl`)** críticos por categoría (armas, armaduras, anillos/amuletos, cinturones, frascos, joyas).
- Combinaciones de afijos que multiplican el precio real vs afijos "trampa" sin liquidez.
- Cómo identificar únicos dependientes de roll o corrupción, y señales prácticas de **price-fixing** o muestras insuficientes (`SIN_DATOS`).

#### 6. Mercado en Tiempo Real y Economía (Currency Exchange & Trade)
- Divisas activas y moneda base de referencia por etapa de liga (Exalted, Chaos, Divine, Regals, Alchs, Omens, Distilled Emotions, etc.).
- Fuentes públicas de precios en tiempo real (Currency Exchange API / CDN y Trade), frecuencia de refresco, liquidez mínima confiable y cálculo de *spread* compra/venta.
- Criterios para clasificar un precio como `FRESCO`, `DATO_DESACTUALIZADO` o `SIN_DATOS`.

#### 7. Reglas de Filtros (`.filter`)
- Sintaxis y bloques válidos de filtros de ítems compatibles con PoE 2 y sincronización en `account:item_filter`.
- Regla de oro para ítems sin precio verificable (`SIN_DATOS`): mantener visibles los únicos/bases dudosas en lugar de ocultarlos o asumir valor cero.

---

### Formato de Salida (Knowledge Pack para Subagentes)

Entrega un documento técnico estructurado con:
1. **Ficha de Versión y Fuentes** (liga actual, parche, fecha de corte).
2. **Secciones 1 a 7** con tablas comparativas, umbrales numéricos verificados y **fronteras exactas entre etapas** (qué define Early vs Mid vs Endgame para que un agente sepa cuándo derivar).
3. **Glosario de Trampas PoE 1 vs PoE 2** (los errores más frecuentes que un agente nunca debe cometer por confusión entre ambos juegos).
4. **Checklist de Datos Faltantes** (qué quedó como `NO_VERIFICADO` o dependiente de consulta en tiempo real).
```

---

## Prompt 2 — Arquitecto de Subagentes en Strands Agents (`github.com/strands-agents`)

````markdown
Eres un Arquitecto Principal de Sistemas Multi-Agente especializado en **Strands Agents** (`github.com/strands-agents`).

Tu objetivo es tomar la **Base de Conocimiento Verificada de Path of Exile 2** adjunta abajo y diseñar e implementar la arquitectura multi-agente completa donde **los subagentes colaboran entre sí y delegan preguntas a otros subagentes cuando no saben o requieren conocimiento de otra área**.

### Entrada: Base de Conocimiento (Salida del Prompt 1)
```text
{{PEGAR_AQUI_SALIDA_DEEP_RESEARCH}}
```

---

### Reglas de Arquitectura y Fidelidad Técnica

1. **Primitivas reales de Strands Agents (`github.com/strands-agents`):**
   - Usa las abstracciones del SDK: `Agent`, `tool` (con **Zod** para entradas y `responseSchema` en `@strands-agents/sdk` TypeScript, o `@tool` en Python), `Swarm` (handoffs autónomos entre pares), `Agents as Tools` (consultas puntuales a especialistas en contexto aislado), `Graph` / `GraphBuilder` (flujos deterministas), **MCP clients** y **hooks**.
2. **Delegación lateral obligatoria ("Si no sé, consulto o transfiero"):**
   - **Consulta puntual (`Agents as Tools` anidado):** cuando un subagente mantiene el control de la respuesta pero necesita un dato específico de otro dominio (p. ej., `mid_game` consulta a `mercado_tiempo_real` para verificar si una pieza entra en 40 Exalted; `objetos_tasacion` consulta a `clases_mecanicas` para saber si cierto afijo escala un arquetipo), invoca al subagente especialista como herramienta sin perder el turno.
   - **Traspaso de control (`Swarm` Handoff):** cuando un subagente detecta que la pregunta raíz pertenece a otro dominio o excede su umbral de certeza (p. ej., `early_game` detecta que el personaje ya está en mapas T15 -> handoff a `endgame`), transfiere la conversación mediante `Swarm` con un resumen limpio de hechos verificados.
3. **Guardrails Anti-Bucles ("Ping-Pong") en `Swarm`:**
   - Configura explícitamente `max_handoffs` / `maxSteps`, `max_iterations`, `repetitive_handoff_detection_window` y `repetitive_handoff_min_unique_agents`.
   - **Regla anti-devolución:** un subagente receptor de un *handoff* tiene prohibido devolver la pregunta al agente origen salvo que aporte un hecho nuevo verificado. Si tampoco tiene certeza o el dato de mercado es `SIN_DATOS`, **cierra la respuesta** declarando con claridad qué falta verificar.
4. **Integridad (`NULL != 0`) y Reglas GGG (`realm=poe2`):**
   - Prohibido inventar precios o convertir `SIN_DATOS` / `DATO_DESACTUALIZADO` en `0`.
   - Cualquier lectura de pantalla/portapapeles solo ocurre por pulsación manual (1 hotkey = 1 lectura), y no se asume acceso a Stash Tabs (`account:stashes` no existe en PoE 2).
   - La salida al jugador final debe ser humana y clara (sin jerga técnica interna).

---

### Subagentes a Diseñar

Diseña **1 Agente de Entrada (`triage_mago`)** + **7 Subagentes Especialistas**:
1. `clases_mecanicas`
2. `early_game`
3. `mid_game`
4. `endgame`
5. `objetos_tasacion`
6. `mercado_tiempo_real`
7. `filtros_botin`

(Además, define qué pipeline determinista corre como `Graph` / `GraphBuilder`, por ejemplo: captura manual por hotkey -> tasación -> validación de sintaxis y respaldo `.bak` de `.filter`.)

---

### Especificación Requerida por Cada Subagente

Para cada uno de los 8 agentes, entrega:

1. **`id`, Rol y Frontera de Alcance:** qué responde directo y qué está explícitamente fuera de su dominio (usando las fronteras del Deep Research).
2. **Mapa de Delegación ("Si no sé, a quién delego"):**
   - **Como Tool (`Agents as Tools`):** qué subagentes consulta sin soltar el control y con qué parámetros.
   - **Como Handoff (`Swarm`):** condiciones exactas en que cede el control completo a otro especialista.
   - **Condición de Parada:** cuándo detiene la cadena y responde al usuario (incluyendo `SIN_DATOS`).
3. **`systemPrompt` completo:** listo para copiar/instanciar, con reglas de PoE 2 extraídas del Deep Research, instrucción explícita de no adivinar si no sabe, y manejo estricto de `NULL != 0`.
4. **Tools y Esquemas Zod (`@strands-agents/sdk`):** entradas tipadas para consultar APIs/datos de PoE 2 y herramientas de consulta lateral entre subagentes.
5. **Salida Estructurada (`responseSchema` en Zod):** incluyendo `status: "resuelto" | "delegado" | "sin_datos"`, `confidence`, `verified_facts`, `missing_data` y `handoff_reason`.
6. **Hooks y 5 Trampas Prohibidas** propias de su dominio (derivadas del glosario PoE 1 vs PoE 2 del Deep Research).

---

### Entregables Finales

1. **Diagrama Mermaid de Topología Strands:** mostrando qué corre en `Swarm` (handoffs), qué corre como `Agents as Tools` (consultas entre pares) y qué corre como `Graph` determinista.
2. **Fichas Completas de los 8 Agentes.**
3. **Configuración Declarativa (`strands-compose` YAML)** equivalente de la topología.
4. **Código Base Funcional en TypeScript (`@strands-agents/sdk` + `zod`)**:
   - Definición de tools Zod compartidas (con validación `NULL != 0`),
   - Instanciación del `Swarm` con límites anti-ping-pong (`maxSteps` / detección repetitiva),
   - Simulación comentada de una consulta mixta (*"¿Por qué me matan en T12 y qué mejoro con 40 exalted sin ocultar únicos sin precio?"*) mostrando exactamente qué subagente consulta a cuál y cómo se cierra sin bucles.
````
