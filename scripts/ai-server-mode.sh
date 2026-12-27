#!/usr/bin/env bash
# Open Atlas — Mac mini Apple Silicon AI Server Mode (toggle on/off + RAM cleanup)
# Usage:
#   ./scripts/ai-server-mode.sh [toggle|on|off|prep|status] [flags]
# Flags:
#   --lan                Bind to 0.0.0.0 so a laptop on the same LAN can connect
#   --thinking           Keep model thinking enabled (default: disabled for fast chat)
#   --kv-bits 4|8        Quantize KV cache for long contexts (optional; disables batching)
#   --include-browsers   Also gracefully quit browsers (Chrome/Arc/Safari/Firefox/Brave)
#   --purge              Run `sudo purge` after cleanup (prompts for password)
#   --dry-run            Show what would be quit/started without changing anything
#
# Env overrides:
#   AI_MODEL       (default: mlx-community/Qwen3-14B-4bit)
#   AI_PORT        (default: 8080)
#   AI_KV_BITS     (default: 8 — holds full native 40960 ctx in ~3.1 GiB on M4 24 GB; set empty to disable)
#   AI_CACHE_BYTES (default: 3758096384 = 3.5 GiB prompt cache cap)

set -euo pipefail
IFS=$'\n\t'

STATE_DIR="${HOME}/.cache/open-atlas-ai"
PID_FILE="${STATE_DIR}/mlx_server.pid"
CAFF_PID_FILE="${STATE_DIR}/caffeinate.pid"
MODEL_FILE="${STATE_DIR}/active_model"
LOG_FILE="${STATE_DIR}/mlx_server.log"

AI_MODEL="${AI_MODEL:-mlx-community/Qwen3-14B-4bit}"
AI_PORT="${AI_PORT:-8080}"
AI_CACHE_BYTES="${AI_CACHE_BYTES:-3758096384}"

CMD="toggle"
USE_LAN=0
ENABLE_THINKING=0
KV_BITS="${AI_KV_BITS-8}"
INCLUDE_BROWSERS=0
DO_PURGE=0
DRY_RUN=0

DEFAULT_APPS=(
  "LM Studio"
  "Docker"
  "Docker Desktop"
  "Slack"
  "Discord"
  "Spotify"
  "Microsoft Teams"
  "zoom.us"
  "Steam"
  "Epic Games Launcher"
)

BROWSER_APPS=(
  "Google Chrome"
  "Arc"
  "Brave Browser"
  "Firefox"
  "Safari"
)

die() {
  printf '[ai-server] ERROR: %s\n' "$*" >&2
  exit 1
}

log() {
  printf '[ai-server] %s\n' "$*"
}

print_usage() {
  sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'
}

parse_args() {
  if [[ $# -gt 0 ]]; then
    case "$1" in
      toggle|on|start|off|stop|eject|prep|clean|status)
        CMD="$1"
        shift
        ;;
      -h|--help|help)
        print_usage
        exit 0
        ;;
    esac
  fi

  while [[ $# -gt 0 ]]; do
    case "$1" in
      --lan) USE_LAN=1 ;;
      --thinking) ENABLE_THINKING=1 ;;
      --kv-bits)
        [[ $# -ge 2 ]] || die "--kv-bits requiere valor (4 u 8)"
        KV_BITS="$2"
        [[ "$KV_BITS" == "4" || "$KV_BITS" == "8" ]] || die "--kv-bits solo acepta 4 u 8"
        shift
        ;;
      --include-browsers) INCLUDE_BROWSERS=1 ;;
      --purge) DO_PURGE=1 ;;
      --dry-run) DRY_RUN=1 ;;
      -h|--help)
        print_usage
        exit 0
        ;;
      *) die "Argumento desconocido: $1" ;;
    esac
    shift
  done
}

find_mlx_bin() {
  if command -v mlx_lm.server >/dev/null 2>&1; then
    command -v mlx_lm.server
  elif [[ -x "${HOME}/.local/bin/mlx_lm.server" ]]; then
    printf '%s\n' "${HOME}/.local/bin/mlx_lm.server"
  else
    die "No se encontró mlx_lm.server. Instálalo con: uv tool install mlx-lm"
  fi
}

get_lan_ip() {
  local ip=""
  ip="$(ipconfig getifaddr en0 2>/dev/null || true)"
  if [[ -z "$ip" ]]; then
    ip="$(ipconfig getifaddr en1 2>/dev/null || true)"
  fi
  printf '%s\n' "${ip:-127.0.0.1}"
}

print_memory_summary() {
  local label="$1"
  local page_size free_pages inactive_pages spec_pages avail_mb total_gb
  page_size="$(sysctl -n hw.pagesize)"
  total_gb="$(sysctl -n hw.memsize | awk '{printf "%.1f", $1/1024/1024/1024}')"
  free_pages="$(vm_stat | awk '/Pages free/ {gsub(/\./,"",$3); print $3}')"
  inactive_pages="$(vm_stat | awk '/Pages inactive/ {gsub(/\./,"",$3); print $3}')"
  spec_pages="$(vm_stat | awk '/Pages speculative/ {gsub(/\./,"",$3); print $3}')"
  free_pages="${free_pages:-0}"
  inactive_pages="${inactive_pages:-0}"
  spec_pages="${spec_pages:-0}"
  avail_mb="$(( (free_pages + inactive_pages + spec_pages) * page_size / 1024 / 1024 ))"
  log "${label}: ~${avail_mb} MiB disponibles (free+inactive+spec) de ${total_gb} GiB unificados"
}

is_pid_running() {
  local pid="$1"
  [[ -n "$pid" && "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null
}

is_mlx_pid() {
  local pid="$1"
  is_pid_running "$pid" || return 1
  local args
  args="$(ps -p "$pid" -o command= 2>/dev/null || true)"
  [[ "$args" == *"mlx_lm.server"* || "$args" == *"mlx_lm"* ]]
}

server_pid() {
  if [[ -f "$PID_FILE" ]]; then
    local pid
    pid="$(tr -d '[:space:]' < "$PID_FILE" || true)"
    if is_mlx_pid "$pid"; then
      printf '%s\n' "$pid"
      return 0
    fi
  fi
  return 1
}

quit_app_gracefully() {
  local app="$1"
  if pgrep -x "$app" >/dev/null 2>&1 || pgrep -f "/${app}\.app/" >/dev/null 2>&1; then
    if [[ "$DRY_RUN" -eq 1 ]]; then
      log "[dry-run] Cerraría: ${app}"
    else
      log "Cerrando ordenadamente: ${app}"
      osascript -e "tell application \"${app}\" to quit" >/dev/null 2>&1 || true
    fi
  fi
}

cleanup_ram() {
  print_memory_summary "RAM antes de limpiar"
  local app
  for app in "${DEFAULT_APPS[@]}"; do
    quit_app_gracefully "$app"
  done
  if [[ "$INCLUDE_BROWSERS" -eq 1 ]]; then
    for app in "${BROWSER_APPS[@]}"; do
      quit_app_gracefully "$app"
    done
  fi
  if [[ "$DRY_RUN" -eq 0 ]]; then
    sleep 1
    if [[ "$DO_PURGE" -eq 1 ]]; then
      log "Ejecutando sudo purge para liberar caché inactiva..."
      sudo purge || log "Aviso: purge cancelado o sin permisos."
    fi
  fi
  print_memory_summary "RAM tras limpiar"
}

show_status() {
  local lan_ip
  lan_ip="$(get_lan_ip)"
  if pid="$(server_pid)"; then
    local active_model="$AI_MODEL"
    if [[ -f "$MODEL_FILE" ]]; then
      active_model="$(cat "$MODEL_FILE" 2>/dev/null || printf '%s' "$AI_MODEL")"
    fi
    log "Estado: ON (mlx_lm.server PID ${pid}, puerto ${AI_PORT})"
    log "URL local:  http://127.0.0.1:${AI_PORT}/v1"
    log "URL LAN:    http://${lan_ip}:${AI_PORT}/v1"
    log "Modelo:     ${active_model}"
    log "Log:        ${LOG_FILE}"
  else
    log "Estado: OFF (ningún servidor mlx_lm.server activo)"
  fi
  print_memory_summary "RAM actual"
  log "Top 6 procesos por RAM:"
  ps -axo rss=,comm= | sort -nr | awk 'NR<=6 {printf "  %6.1f MiB  %s\n", $1/1024, $2}'
}

stop_server() {
  local pid=""
  if pid="$(server_pid)"; then
    if [[ "$DRY_RUN" -eq 1 ]]; then
      log "[dry-run] Detendría mlx_lm.server (PID ${pid}) y liberaría el modelo de RAM."
      return 0
    fi
    print_memory_summary "RAM antes de eject"
    log "Deteniendo mlx_lm.server (PID ${pid}) para liberar el modelo de RAM unificada/Metal..."
    kill -TERM "$pid" 2>/dev/null || true
    local i
    for i in $(seq 1 20); do
      if ! is_pid_running "$pid"; then
        break
      fi
      sleep 0.25
    done
    if is_pid_running "$pid"; then
      log "SIGTERM tardó >5s; forzando KILL al PID ${pid}..."
      kill -KILL "$pid" 2>/dev/null || true
      sleep 0.5
    fi
    rm -f "$PID_FILE" "$MODEL_FILE"
  else
    rm -f "$PID_FILE" "$MODEL_FILE"
    log "mlx_lm.server ya estaba apagado."
  fi

  # Stop caffeinate helper started by this script
  if [[ -f "$CAFF_PID_FILE" ]]; then
    local cpid
    cpid="$(tr -d '[:space:]' < "$CAFF_PID_FILE" || true)"
    if is_pid_running "$cpid"; then
      kill -TERM "$cpid" 2>/dev/null || true
    fi
    rm -f "$CAFF_PID_FILE"
  fi

  # Also check if any orphan mlx_lm.server was started outside PID file
  local orphans=""
  orphans="$(pgrep -f "mlx_lm\.server" || true)"
  if [[ -n "$orphans" ]]; then
    log "Aviso: hay otros procesos mlx_lm.server vivos (${orphans//$'\n'/, }); no los toqué."
  fi

  if [[ "$DO_PURGE" -eq 1 && "$DRY_RUN" -eq 0 ]]; then
    log "Ejecutando sudo purge..."
    sudo purge || log "Aviso: purge cancelado o sin permisos."
  fi
  print_memory_summary "RAM tras eject"
  log "Modo Server IA: OFF (modelo expulsado de RAM)"
}

start_server() {
  if pid="$(server_pid)"; then
    log "Ya está encendido (PID ${pid}, puerto ${AI_PORT}). Usa 'off' o 'toggle' para apagar."
    return 0
  fi

  local mlx_bin host lan_ip
  mlx_bin="$(find_mlx_bin)"
  if [[ "$USE_LAN" -eq 1 ]]; then
    host="0.0.0.0"
  else
    host="127.0.0.1"
  fi
  lan_ip="$(get_lan_ip)"

  cleanup_ram

  local args=(
    --model "$AI_MODEL"
    --host "$host"
    --port "$AI_PORT"
    --max-tokens 1024
    --prompt-cache-bytes "$AI_CACHE_BYTES"
  )
  if [[ "$ENABLE_THINKING" -eq 0 ]]; then
    args+=(--chat-template-args '{"enable_thinking":false}')
  fi
  if [[ -n "$KV_BITS" ]]; then
    args+=(--kv-bits "$KV_BITS")
  fi

  if [[ "$DRY_RUN" -eq 1 ]]; then
    local IFS=' '
    log "[dry-run] Lanzaría: ${mlx_bin} ${args[*]}"
    return 0
  fi

  mkdir -p "$STATE_DIR"
  log "Arrancando mlx_lm.server en ${host}:${AI_PORT} (${AI_MODEL})..."
  nohup "$mlx_bin" "${args[@]}" >"$LOG_FILE" 2>&1 &
  local spid=$!
  printf '%s\n' "$spid" > "$PID_FILE"
  printf '%s\n' "$AI_MODEL" > "$MODEL_FILE"

  # Prevent idle system/network sleep while serving
  nohup caffeinate -i -m -w "$spid" >/dev/null 2>&1 &
  printf '%s\n' "$!" > "$CAFF_PID_FILE"

  local ready=0
  local i
  for i in $(seq 1 60); do
    if ! is_pid_running "$spid"; then
      rm -f "$PID_FILE" "$CAFF_PID_FILE"
      tail -n 20 "$LOG_FILE" >&2 || true
      die "mlx_lm.server salió inesperadamente. Revisa ${LOG_FILE}"
    fi
    if curl -sf --max-time 1 "http://127.0.0.1:${AI_PORT}/v1/models" >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 0.5
  done

  if [[ "$ready" -eq 1 ]]; then
    log "Modo Server IA: ON (PID ${spid})"
    log "Endpoint local:  http://127.0.0.1:${AI_PORT}/v1"
    if [[ "$USE_LAN" -eq 1 ]]; then
      log "Endpoint laptop: http://${lan_ip}:${AI_PORT}/v1"
    fi
    log "Para apagar y expulsar el modelo de RAM: ./scripts/ai-server-mode.sh off (o toggle)"
  else
    log "Aviso: PID ${spid} sigue cargando el modelo; revisa: tail -f ${LOG_FILE}"
  fi
}

main() {
  parse_args "$@"
  case "$CMD" in
    toggle)
      if server_pid >/dev/null 2>&1; then
        stop_server
      else
        start_server
      fi
      ;;
    on|start) start_server ;;
    off|stop|eject) stop_server ;;
    prep|clean) cleanup_ram ;;
    status) show_status ;;
  esac
}

main "$@"
