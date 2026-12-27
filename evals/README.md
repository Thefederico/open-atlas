# Open Atlas — Batería de Evaluaciones Inicial (`evals/`)

Batería de evaluación **Capa 1 (determinista)** diseñada a partir del estado real del arnés `open-atlas` (`src-tauri/src/guild.rs`, `knowledge.rs`, `platform.rs`) y alineada con las prácticas de ingeniería de evaluaciones en producción:

- **`golden_dataset.v1.jsonl`**: 36 casos iniciales balanceados (`pass` y `fail` por cada regla) divididos en:
  - `split: "ci"` — suite rápida de regresión continua.
  - `split: "holdout"` — partición reservada (~20–25%) para auditar sobreajuste (Ley de Goodhart).
  - Etiqueta `gap_probe` — casos de evasión léxica/mixta que evidencian brechas conocidas del arnés actual sin romper el gate estricto de CI.
- **`run_eval.py`**: runner local sin dependencias externas (Python 3 stdlib) que replica las reglas actuales de `audit_poe2_traps`, `mentions_zero_price`, `audit_text_output`, `sanitize_llm_output`, `classify_intent` y `validate_poe2_filter` + `guardian_audit`. Incluye:
  - 4 controles negativos obligatorios (evitan aserciones desconectadas).
  - Intervalo de confianza **Wilson 95%** por categoría y global.
  - Comparación pareada entre corridas con **Prueba Exacta de McNemar** (`--compare`).

## Uso

```bash
# Ejecutar toda la batería (ci + holdout)
python3 evals/run_eval.py

# Solo suite CI en modo bloqueante (falla si cae un caso que no sea gap_probe)
python3 evals/run_eval.py --split ci --strict

# Guardar línea base y comparar cambios posteriores con McNemar exacto
python3 evals/run_eval.py --json-out evals/baseline.v1.json
python3 evals/run_eval.py --compare evals/baseline.v1.json
```

## Próximos pasos hacia producción

1. **Error analysis sobre trazas reales (30 manuales -> 100 axiales)**: capturar fallos reales de Ollama/Qwen3-14B (`mago_text_veto`, salidas vacías tras `<think>`, alucinaciones de mecánicas).
2. **Métricas de inferencia y `pass^k` en Rust**: instrumentar `TTFT`, `ITL`, `thinking_tokens` (pre-strip de `<think>`), `epochs (k=3..5)` y `CPSE` cuando se ejecute `StrandsRuntime` (ADR-001 P1).
3. **Capa 3 (LLM-as-a-Judge calibrado)**: crear un juez binario `Pass/Fail` de fidelidad al `Contexto` (sin inventar requisitos ni errores de sistema) con 100–200 ejemplos etiquetados y corrección de Rogan-Gladen.
