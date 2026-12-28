use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;

use crate::models::{DiffLine, FilterDiff, FilterStageState, PlatformCapabilities};

pub fn detect_capabilities() -> PlatformCapabilities {
    detect_capabilities_with_mode_b(true, "Ctrl+Shift+D", None)
}

pub fn detect_capabilities_with_mode_b(
    mode_b_strict_hotkey: bool,
    mode_b_hotkey: &str,
    last_mode_b_capture_utc: Option<String>,
) -> PlatformCapabilities {
    // Win32 WS_EX_NOACTIVATE / WS_EX_TRANSPARENT and WGC+OCR are staged as Windows-target
    // stubs until verified on Windows hardware (next ask: Windows CI + hardware verification).
    let capture_rule = if mode_b_strict_hotkey {
        format!("Estricto GGG: 1 pulsación manual de {mode_b_hotkey} = 1 captura WGC/OCR (sin polling continuo)")
    } else {
        "Modo flexible (desactivado para revisión OAuth de GGG; activa hotkey estricto antes de solicitar client_id)".to_string()
    };
    PlatformCapabilities {
        os: std::env::consts::OS.to_string(),
        win32_noactivate_supported: false,
        wgc_ocr_supported: false,
        mode_a_rule: "1 pulsación manual = 1 lectura (vista previa; Win32 NOACTIVATE pendiente de prueba en Windows)".to_string(),
        ggg_tos_note: "Cumplimiento GGG: Zero-Config (PoB2 + Client.txt + .filter/.bak); POESESSID prohibido; WGC/OCR pendiente de prueba en Windows".to_string(),
        mode_b_strict_hotkey,
        mode_b_hotkey: mode_b_hotkey.to_string(),
        mode_b_capture_rule: capture_rule,
        last_mode_b_capture_utc,
    }
}

/// Enforces GGG Developer Docs rule: screen/clipboard capture is only allowed once per manual keypress.
pub fn enforce_mode_b_capture_policy(
    strict_hotkey: bool,
    manual_hotkey_triggered: bool,
) -> Result<(), String> {
    if strict_hotkey && !manual_hotkey_triggered {
        return Err(
            "Política GGG (Modo B estricto): captura rechazada porque no provino de una pulsación manual de tecla (1 acción humana = 1 captura)."
                .to_string(),
        );
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub mod win32_overlay {
    /// Win32 extended window style constants documented in open_atlas_arquitectura_t_cnica_v3.md.
    pub const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    pub const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    pub const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
    pub const SW_SHOWNOACTIVATE: i32 = 4;
}

/// Deterministic PoE 2 `.filter` syntax + shadowed-rule + quote + operand validator.
pub fn validate_poe2_filter(content: &str) -> (Vec<String>, Vec<String>, u32) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut block_count: u32 = 0;
    let mut seen_catchall_hide = false;
    let mut current_is_hide = false;
    let mut current_has_conditions = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        // Reject unbalanced quotes
        if line.matches('"').count() % 2 != 0 {
            errors.push(format!("Line {line_no}: unbalanced quotes in `{line}`."));
            continue;
        }
        if line == "Show" || line == "Hide" {
            if block_count > 0 && current_is_hide && !current_has_conditions {
                seen_catchall_hide = true;
            }
            block_count += 1;
            current_is_hide = line == "Hide";
            current_has_conditions = false;
            if seen_catchall_hide && line == "Show" {
                warnings.push(format!(
                    "Line {line_no}: Show block may be shadowed by an earlier unconditional Hide block."
                ));
            }
            continue;
        }

        // PoE 1 syntax traps forbidden in PoE 2 filters
        if line.starts_with("MapTier") || line.starts_with("SocketGroup") {
            errors.push(format!(
                "Line {line_no}: PoE 1 keyword `{line}` is invalid in PoE 2 (use Waystones / sockets)."
            ));
            continue;
        }

        let valid_prefixes = [
            "Class",
            "BaseType",
            "Rarity",
            "ItemLevel",
            "AreaLevel",
            "WaystoneTier",
            "UnidentifiedItemTier",
            "Quality",
            "StackSize",
            "SetFontSize",
            "SetTextColor",
            "SetBorderColor",
            "SetBackgroundColor",
            "PlayAlertSound",
            "PlayEffect",
            "MinimapIcon",
            "CustomAlertSound",
        ];
        let parts: Vec<&str> = line.split_whitespace().collect();
        let keyword = parts[0];
        if !valid_prefixes.contains(&keyword) {
            errors.push(format!("Line {line_no}: unknown or unverified filter directive `{keyword}`."));
            continue;
        }
        if parts.len() < 2 {
            errors.push(format!("Line {line_no}: `{keyword}` is missing an operand."));
            continue;
        }

        // Validate numeric/operator directives so `WaystoneTier banana` fails cleanly
        match keyword {
            "ItemLevel" | "AreaLevel" | "WaystoneTier" | "UnidentifiedItemTier" | "Quality" | "StackSize" => {
                let last = parts.last().copied().unwrap_or("");
                if last.parse::<i64>().is_err() {
                    errors.push(format!("Line {line_no}: `{keyword}` requires an integer value, got `{last}`."));
                }
            }
            "SetFontSize" => {
                if parts.len() != 2 || parts[1].parse::<u8>().map(|n| !(18..=45).contains(&n)).unwrap_or(true) {
                    errors.push(format!("Line {line_no}: `SetFontSize` requires integer 18..=45."));
                }
            }
            "SetBorderColor" | "SetTextColor" | "SetBackgroundColor" => {
                if !(4..=5).contains(&parts.len()) || !parts[1..].iter().all(|p| p.parse::<u8>().is_ok()) {
                    errors.push(format!("Line {line_no}: `{keyword}` requires 3 or 4 byte RGBA values (0..=255)."));
                }
            }
            "Rarity" => {
                let valid_rarities = ["Normal", "Magic", "Rare", "Unique"];
                let last = parts.last().copied().unwrap_or("");
                if !valid_rarities.contains(&last) {
                    errors.push(format!("Line {line_no}: `Rarity` requires Normal/Magic/Rare/Unique, got `{last}`."));
                }
            }
            "Class" | "BaseType" => {
                let first = parts[1];
                let starts_valid_operand = |tok: &str| {
                    tok.starts_with('"')
                        || tok.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
                };
                if first == "==" || first == "=" {
                    let operand = parts.get(2).copied().unwrap_or("");
                    if operand.is_empty() || !starts_valid_operand(operand) {
                        errors.push(format!(
                            "Line {line_no}: `{keyword} {first}` requires a quoted or named operand."
                        ));
                    }
                } else if !starts_valid_operand(first) {
                    errors.push(format!(
                        "Line {line_no}: `{keyword}` only supports exact `==`, `=`, or quoted/named substring matching in PoE 2, not `{first}`."
                    ));
                }
            }
            _ => {}
        }

        if !keyword.starts_with("Set")
            && !keyword.starts_with("Play")
            && !keyword.starts_with("Minimap")
            && !keyword.starts_with("Custom")
        {
            current_has_conditions = true;
        }
    }

    if block_count == 0 {
        errors.push("Filter contains zero Show/Hide blocks.".to_string());
    }

    (errors, warnings, block_count)
}

/// Stages a proposed `.filter` into an isolated staging file, validates it, and computes diff.
pub fn stage_filter_proposal(
    target_path: &Path,
    staging_dir: &Path,
    proposed_content: &str,
) -> Result<FilterDiff, String> {
    fs::create_dir_all(staging_dir).map_err(|e| format!("staging mkdir failed: {e}"))?;
    let staged_path = staging_dir.join("candidate.filter");
    fs::write(&staged_path, proposed_content).map_err(|e| format!("staging write failed: {e}"))?;

    let existing = if target_path.exists() {
        fs::read_to_string(target_path).unwrap_or_default()
    } else {
        String::new()
    };

    let (syntax_errors, shadowed_warnings, affected_rules) = validate_poe2_filter(proposed_content);
    let stage_state = if syntax_errors.is_empty() {
        FilterStageState::StagedValid
    } else {
        FilterStageState::StagedInvalid
    };

    let mut diff_lines = Vec::new();
    let old_lines: Vec<&str> = existing.lines().collect();
    for line in proposed_content.lines() {
        if line.contains("SIN_DATOS") || line.contains("NULL") {
            diff_lines.push(DiffLine {
                kind: "null".to_string(),
                text: format!("= {line}"),
            });
        } else if !old_lines.contains(&line) {
            diff_lines.push(DiffLine {
                kind: "add".to_string(),
                text: format!("+ {line}"),
            });
        } else {
            diff_lines.push(DiffLine {
                kind: "ctx".to_string(),
                text: format!("  {line}"),
            });
        }
    }
    for old in old_lines {
        if !proposed_content.lines().any(|l| l == old) {
            diff_lines.push(DiffLine {
                kind: "del".to_string(),
                text: format!("- {old}"),
            });
        }
    }

    Ok(FilterDiff {
        target_path: target_path.display().to_string(),
        staged_path: staged_path.display().to_string(),
        backup_path: None,
        stage_state,
        affected_rules,
        syntax_errors,
        shadowed_warnings,
        diff_lines,
        staged_content: proposed_content.to_string(),
    })
}

/// Atomically applies a validated staged filter after creating a timestamped `.bak` copy.
pub fn apply_staged_filter_atomic(
    target_path: &Path,
    backup_dir: &Path,
    staged_diff: &FilterDiff,
) -> Result<FilterDiff, String> {
    if staged_diff.stage_state != FilterStageState::StagedValid {
        return Err("Refusing to apply: filter is not in StagedValid state.".to_string());
    }
    if !staged_diff.syntax_errors.is_empty() {
        return Err("Refusing to apply: staged filter has syntax errors.".to_string());
    }

    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("target parent mkdir failed: {e}"))?;
    }
    fs::create_dir_all(backup_dir).map_err(|e| format!("backup mkdir failed: {e}"))?;

    let backup_path: Option<PathBuf> = if target_path.exists() {
        let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
        let bak = backup_dir.join(format!("open_atlas.{stamp}.filter.bak"));
        fs::copy(target_path, &bak).map_err(|e| format!("backup copy failed: {e}"))?;
        Some(bak)
    } else {
        None
    };

    // Write sibling temp file and rename atomically on same filesystem.
    let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_target = parent.join(".open_atlas_filter.tmp");
    fs::write(&tmp_target, &staged_diff.staged_content)
        .map_err(|e| format!("temp filter write failed: {e}"))?;
    fs::rename(&tmp_target, target_path).map_err(|e| format!("atomic rename failed: {e}"))?;

    let mut applied = staged_diff.clone();
    applied.backup_path = backup_path.map(|p| p.display().to_string());
    applied.stage_state = FilterStageState::AppliedWithBak;
    Ok(applied)
}
