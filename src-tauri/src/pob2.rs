use std::collections::HashMap;
use std::io::Read;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::Utc;
use flate2::read::ZlibDecoder;

use crate::auth::assert_no_poesessid;
use crate::models::{CharacterProfile, CharacterSlot, CharacterSourceOrigin};

const MAX_INPUT_BYTES: usize = 256 * 1024;
const MAX_DECOMPRESSED_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GEMS: usize = 48;

/// Decodes a Path of Building 2 share code (Base64 + zlib) or direct XML string.
/// Enforces strict size caps and refuses `POESESSID`.
pub fn decode_pob2_xml(raw: &str) -> Result<String, String> {
    assert_no_poesessid(raw, "PoB2 import")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Entrada PoB2 vacía.".to_string());
    }
    if trimmed.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "Entrada PoB2 demasiado grande ({} bytes; máximo {MAX_INPUT_BYTES}).",
            trimmed.len()
        ));
    }

    if trimmed.starts_with('<') {
        if !trimmed.contains("<PathOfBuilding") {
            return Err("El XML proporcionado no parece un export válido de Path of Building 2.".to_string());
        }
        return Ok(trimmed.to_string());
    }

    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = URL_SAFE
        .decode(&compact)
        .or_else(|_| URL_SAFE_NO_PAD.decode(&compact))
        .or_else(|_| STANDARD.decode(&compact))
        .or_else(|_| STANDARD_NO_PAD.decode(&compact))
        .map_err(|e| format!("Código PoB2 Base64 inválido: {e}"))?;

    let mut decoder = ZlibDecoder::new(decoded.as_slice()).take(MAX_DECOMPRESSED_BYTES + 1);
    let mut xml_bytes = Vec::new();
    decoder
        .read_to_end(&mut xml_bytes)
        .map_err(|e| format!("Descompresión zlib PoB2 falló: {e}"))?;
    if xml_bytes.len() as u64 > MAX_DECOMPRESSED_BYTES {
        return Err("El export PoB2 descomprimido excede el límite seguro de 4 MiB.".to_string());
    }

    let xml = String::from_utf8(xml_bytes)
        .map_err(|e| format!("El XML PoB2 no es UTF-8 válido: {e}"))?;
    if !xml.contains("<PathOfBuilding") {
        return Err("El contenido descomprimido no contiene `<PathOfBuilding`.".to_string());
    }
    Ok(xml)
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle_dq = format!("{attr}=\"");
    if let Some(start) = tag.find(&needle_dq) {
        let rest = &tag[start + needle_dq.len()..];
        if let Some(end) = rest.find('"') {
            return Some(unescape_xml(&rest[..end]));
        }
    }
    let needle_sq = format!("{attr}='");
    if let Some(start) = tag.find(&needle_sq) {
        let rest = &tag[start + needle_sq.len()..];
        if let Some(end) = rest.find('\'') {
            return Some(unescape_xml(&rest[..end]));
        }
    }
    None
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn parse_optional_f64_i16(raw: Option<String>) -> Option<i16> {
    raw.and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round() as i16)
}

fn parse_optional_f64_u32(raw: Option<String>) -> Option<u32> {
    raw.and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.round() as u32)
}

fn parse_optional_f64_u16(raw: Option<String>) -> Option<u16> {
    raw.and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.round() as u16)
}

fn map_pob_slot_name(raw: &str) -> String {
    match raw.trim() {
        "Weapon 1" => "Weapon".to_string(),
        "Weapon 2" => "Offhand".to_string(),
        "Body Armour" | "Helmet" | "Gloves" | "Boots" | "Amulet" | "Ring 1" | "Ring 2" | "Belt" => {
            raw.trim().to_string()
        }
        other => other.to_string(),
    }
}

fn parse_pob_item_block(slot_name: &str, block: &str) -> Option<CharacterSlot> {
    let lines: Vec<&str> = block
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut rarity = "Rare".to_string();
    let mut name_lines = Vec::new();
    let mut ilvl: u16 = 0;
    let mut stats = Vec::new();

    for line in &lines {
        if let Some(rest) = line.strip_prefix("Rarity:") {
            rarity = rest.trim().to_string();
            continue;
        }
        if let Some(rest) = line.strip_prefix("Item Level:") {
            ilvl = rest.trim().parse::<u16>().unwrap_or(0);
            continue;
        }
        if let Some(rest) = line.strip_prefix("LevelReq:") {
            if ilvl == 0 {
                ilvl = rest.trim().parse::<u16>().unwrap_or(0);
            }
            continue;
        }
        if line.starts_with("Unique ID:")
            || line.starts_with("Implicits:")
            || line.starts_with("Quality:")
            || line.starts_with("Sockets:")
            || line.starts_with("Selected Variant:")
            || line.starts_with("Variant:")
            || line.starts_with("Has Alt Variant")
            || line.starts_with("League:")
        {
            continue;
        }
        if name_lines.len() < 2 && !line.contains('%') && !line.starts_with('+') && !line.starts_with("Requires") {
            name_lines.push(*line);
        } else if stats.len() < 3 && (line.starts_with('+') || line.contains("to ") || line.contains('%')) {
            stats.push(line.replace("{range:", "").trim().to_string());
        }
    }

    let item_name = if name_lines.is_empty() {
        "Ítem PoB2".to_string()
    } else {
        name_lines.join(" ")
    };
    let stats_summary = if stats.is_empty() {
        "Importado de PoB2".to_string()
    } else {
        stats.join(" · ")
    };

    Some(CharacterSlot {
        slot: map_pob_slot_name(slot_name),
        item_name,
        rarity,
        ilvl,
        stats_summary,
    })
}

/// Parses a decoded PoB2 XML document into a `CharacterProfile` with `source_origin = Pob2`.
/// Any stat not explicitly present in the XML remains `None` (`NULL != 0`).
pub fn parse_pob2_xml(
    xml: &str,
    existing_budget_exalted: f64,
    existing_budget_divine: f64,
) -> Result<CharacterProfile, String> {
    assert_no_poesessid(xml, "PoB2 XML")?;
    if !xml.contains("<PathOfBuilding") {
        return Err("XML PoB2 inválido: falta etiqueta `<PathOfBuilding>`.".to_string());
    }

    // Parse <Build ...>
    let mut name = "PoB2_Exile".to_string();
    let mut class_name = "Unknown".to_string();
    let mut ascendancy = "Unascended".to_string();
    let mut level: Option<u16> = None;

    if let Some(build_start) = xml.find("<Build") {
        let rest = &xml[build_start..];
        if let Some(tag_end) = rest.find('>') {
            let tag = &rest[..=tag_end];
            if let Some(cn) = extract_attr(tag, "characterName").filter(|s| !s.trim().is_empty()) {
                name = cn;
            }
            if let Some(cls) = extract_attr(tag, "className").filter(|s| !s.trim().is_empty()) {
                class_name = cls;
            }
            if let Some(asc) = extract_attr(tag, "ascendClassName").filter(|s| !s.trim().is_empty()) {
                ascendancy = asc;
            }
            level = parse_optional_f64_u16(extract_attr(tag, "level"));
            if name == "PoB2_Exile" && ascendancy != "Unascended" {
                name = format!("PoB2_{ascendancy}");
            }
        }
    }

    // Parse <PlayerStat stat="..." value="..."/> — missing stats remain None!
    let mut player_stats: HashMap<String, String> = HashMap::new();
    let mut search = xml;
    while let Some(idx) = search.find("<PlayerStat") {
        let rest = &search[idx..];
        if let Some(end) = rest.find('>') {
            let tag = &rest[..=end];
            if let (Some(k), Some(v)) = (extract_attr(tag, "stat"), extract_attr(tag, "value")) {
                player_stats.insert(k, v);
            }
            search = &rest[end + 1..];
        } else {
            break;
        }
    }

    let life = parse_optional_f64_u32(player_stats.get("Life").cloned());
    let energy_shield = parse_optional_f64_u32(player_stats.get("EnergyShield").cloned());
    let spirit_max = parse_optional_f64_u16(
        player_stats
            .get("SpiritMax")
            .or_else(|| player_stats.get("Spirit"))
            .cloned(),
    );
    let spirit_used = parse_optional_f64_u16(player_stats.get("SpiritUsed").cloned());
    let res_fire = parse_optional_f64_i16(player_stats.get("FireResist").cloned());
    let res_cold = parse_optional_f64_i16(player_stats.get("ColdResist").cloned());
    let res_lightning = parse_optional_f64_i16(player_stats.get("LightningResist").cloned());
    let res_chaos = parse_optional_f64_i16(player_stats.get("ChaosResist").cloned());

    // Parse <Gem nameSpec="..."/>
    let mut gems = Vec::new();
    let mut gem_search = xml;
    while let Some(idx) = gem_search.find("<Gem ") {
        let rest = &gem_search[idx..];
        if let Some(end) = rest.find('>') {
            let tag = &rest[..=end];
            if let Some(gem_name) = extract_attr(tag, "nameSpec").filter(|s| !s.trim().is_empty()) {
                if !gems.iter().any(|g: &String| g == &gem_name) && gems.len() < MAX_GEMS {
                    gems.push(gem_name);
                }
            }
            gem_search = &rest[end + 1..];
        } else {
            break;
        }
    }

    // Parse <Spec nodes="..."/>
    let mut passive_nodes_count: Option<u16> = None;
    if let Some(idx) = xml.find("<Spec ") {
        let rest = &xml[idx..];
        if let Some(end) = rest.find('>') {
            let tag = &rest[..=end];
            if let Some(nodes_str) = extract_attr(tag, "nodes") {
                let count = nodes_str
                    .split(',')
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .count();
                if count > 0 {
                    passive_nodes_count = Some(count.min(u16::MAX as usize) as u16);
                }
            }
        }
    }

    // Parse <Item id="...">...</Item>
    let mut items_by_id: HashMap<String, String> = HashMap::new();
    let mut item_search = xml;
    while let Some(idx) = item_search.find("<Item ") {
        let rest = &item_search[idx..];
        let Some(tag_end) = rest.find('>') else { break };
        let tag = &rest[..=tag_end];
        let after_tag = &rest[tag_end + 1..];
        let Some(close_idx) = after_tag.find("</Item>") else { break };
        if let Some(id) = extract_attr(tag, "id") {
            items_by_id.insert(id, unescape_xml(&after_tag[..close_idx]));
        }
        item_search = &after_tag[close_idx + "</Item>".len()..];
    }

    // Parse <Slot name="..." itemId="..."/>
    let mut slots = Vec::new();
    let mut slot_search = xml;
    while let Some(idx) = slot_search.find("<Slot ") {
        let rest = &slot_search[idx..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..=end];
        if let (Some(slot_name), Some(item_id)) =
            (extract_attr(tag, "name"), extract_attr(tag, "itemId"))
        {
            if item_id != "0" {
                if let Some(raw_item) = items_by_id.get(&item_id) {
                    if let Some(slot) = parse_pob_item_block(&slot_name, raw_item) {
                        slots.push(slot);
                    }
                }
            }
        }
        slot_search = &rest[end + 1..];
    }

    Ok(CharacterProfile {
        name,
        class_name,
        ascendancy,
        level,
        league: "Conquerors of Wraeclast".to_string(),
        area_tier: "PoB2 Import".to_string(),
        life,
        energy_shield,
        spirit_used,
        spirit_max,
        res_fire,
        res_cold,
        res_lightning,
        res_chaos,
        budget_exalted: existing_budget_exalted,
        budget_divine: existing_budget_divine,
        slots,
        source_origin: CharacterSourceOrigin::Pob2,
        gems,
        passive_nodes_count,
        updated_at_utc: Some(Utc::now().to_rfc3339()),
    })
}

fn map_item_class_to_slot(item_class: &str) -> String {
    let lower = item_class.to_ascii_lowercase();
    if lower.contains("helmet") {
        "Helmet".into()
    } else if lower.contains("body armour") {
        "Body Armour".into()
    } else if lower.contains("glove") {
        "Gloves".into()
    } else if lower.contains("boot") {
        "Boots".into()
    } else if lower.contains("belt") {
        "Belt".into()
    } else if lower.contains("amulet") {
        "Amulet".into()
    } else if lower.contains("ring") {
        "Ring 2".into()
    } else if lower.contains("shield") || lower.contains("buckler") || lower.contains("focus") || lower.contains("quiver") {
        "Offhand".into()
    } else {
        "Weapon".into()
    }
}

fn extract_trailing_number(line: &str) -> Option<i32> {
    let num_part: String = line
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    num_part.parse::<i32>().ok()
}

/// Parses manual clipboard input: either a PoE 2 Ctrl+C item block or a simple stat block.
/// Strictly rejects `POESESSID`, sets `source_origin = Clipboard`, and preserves `None` for unobserved stats.
pub fn parse_clipboard_item_or_stats(
    raw: &str,
    current: &CharacterProfile,
) -> Result<CharacterProfile, String> {
    assert_no_poesessid(raw, "clipboard import")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Portapapeles vacío.".to_string());
    }
    if trimmed.len() > MAX_INPUT_BYTES {
        return Err("Texto de portapapeles demasiado grande.".to_string());
    }

    let mut updated = current.clone();
    updated.source_origin = CharacterSourceOrigin::Clipboard;
    updated.updated_at_utc = Some(Utc::now().to_rfc3339());

    if trimmed.contains("Rarity:") {
        let mut item_class = String::new();
        let mut rarity = "Rare".to_string();
        let mut ilvl: u16 = 0;
        let mut name_lines = Vec::new();
        let mut mods = Vec::new();
        let mut section = 0usize;

        for line in trimmed.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
            if line == "--------" {
                section += 1;
                continue;
            }
            if let Some(v) = line.strip_prefix("Item Class:") {
                item_class = v.trim().to_string();
                continue;
            }
            if let Some(v) = line.strip_prefix("Rarity:") {
                rarity = v.trim().to_string();
                continue;
            }
            if let Some(v) = line.strip_prefix("Item Level:") {
                ilvl = v.trim().parse::<u16>().unwrap_or(0);
                continue;
            }
            if section == 0 {
                name_lines.push(line);
            } else if section >= 2
                && mods.len() < 4
                && (line.starts_with('+') || line.contains('%') || line.contains("to "))
            {
                mods.push(line.to_string());
            }
        }

        let slot_name = map_item_class_to_slot(&item_class);
        let item_name = if name_lines.is_empty() {
            "Ítem del portapapeles".to_string()
        } else {
            name_lines.join(" ")
        };
        let stats_summary = if mods.is_empty() {
            "Importado desde portapapeles".to_string()
        } else {
            mods.join(" · ")
        };

        let new_slot = CharacterSlot {
            slot: slot_name.clone(),
            item_name,
            rarity,
            ilvl,
            stats_summary,
        };
        if let Some(existing) = updated.slots.iter_mut().find(|s| s.slot == slot_name) {
            *existing = new_slot;
        } else {
            updated.slots.push(new_slot);
        }
        return Ok(updated);
    }

    // Simple pasted stat block (`Life: 2100`, `Fire Res: 75%`, `Chaos Res: -5%`, etc.)
    let mut matched_any = false;
    for line in trimmed.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        let lower = line.to_ascii_lowercase();
        let Some((_, rhs)) = line.split_once(':') else {
            continue;
        };
        let Some(num) = extract_trailing_number(rhs) else {
            continue;
        };
        if lower.starts_with("level:") {
            if num >= 1 {
                updated.level = Some(num as u16);
                matched_any = true;
            }
        } else if lower.starts_with("life:") {
            if num >= 0 {
                updated.life = Some(num as u32);
                matched_any = true;
            }
        } else if lower.starts_with("es:") || lower.starts_with("energy shield:") {
            if num >= 0 {
                updated.energy_shield = Some(num as u32);
                matched_any = true;
            }
        } else if lower.starts_with("fire res:") || lower.starts_with("fuego:") {
            updated.res_fire = Some(num.clamp(-200, 100) as i16);
            matched_any = true;
        } else if lower.starts_with("cold res:") || lower.starts_with("frío:") || lower.starts_with("frio:") {
            updated.res_cold = Some(num.clamp(-200, 100) as i16);
            matched_any = true;
        } else if lower.starts_with("lightning res:") || lower.starts_with("rayo:") {
            updated.res_lightning = Some(num.clamp(-200, 100) as i16);
            matched_any = true;
        } else if lower.starts_with("chaos res:") || lower.starts_with("caos:") {
            updated.res_chaos = Some(num.clamp(-200, 100) as i16);
            matched_any = true;
        } else if lower.starts_with("spirit:") {
            if num >= 0 {
                updated.spirit_max = Some(num as u16);
                matched_any = true;
            }
        }
    }

    if !matched_any {
        return Err(
            "No se reconoció un ítem PoE 2 (`Rarity:`) ni un bloque de estadísticas (`Life:`, `Chaos Res:`, etc.)."
                .to_string(),
        );
    }
    Ok(updated)
}
