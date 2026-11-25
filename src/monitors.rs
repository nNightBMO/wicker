use std::process::Command;

#[derive(Debug, Clone)]
pub struct Monitor {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

pub fn get_monitors() -> Vec<Monitor> {
    // Try hyprctl first (most reliable on Hyprland)
    if let Some(monitors) = get_monitors_hyprctl() {
        if !monitors.is_empty() {
            return monitors;
        }
    }

    // Fallback: try wlr-randr
    if let Some(monitors) = get_monitors_wlr_randr() {
        if !monitors.is_empty() {
            return monitors;
        }
    }

    // Final fallback: single generic monitor
    vec![Monitor {
        name: "default".to_string(),
        width: 1920,
        height: 1080,
    }]
}

fn get_monitors_hyprctl() -> Option<Vec<Monitor>> {
    let output = Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let arr = json.as_array()?;

    let monitors: Vec<Monitor> = arr.iter().filter_map(|m| {
        let name = m["name"].as_str()?.to_string();
        let width = m["width"].as_u64().unwrap_or(1920) as u32;
        let height = m["height"].as_u64().unwrap_or(1080) as u32;
        Some(Monitor { name, width, height })
    }).collect();

    Some(monitors)
}

fn get_monitors_wlr_randr() -> Option<Vec<Monitor>> {
    let output = Command::new("wlr-randr")
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut monitors = Vec::new();
    let mut current_name: Option<String> = None;

    for line in text.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            current_name = line.split_whitespace().next().map(str::to_string);
        }
        if line.contains("current") {
            if let Some(name) = current_name.clone() {
                let parts: Vec<&str> = line.trim().split_whitespace().collect();
                if parts.len() >= 1 {
                    let res: Vec<&str> = parts[0].split('x').collect();
                    if res.len() == 2 {
                        let width = res[0].parse().unwrap_or(1920);
                        let height = res[1].parse().unwrap_or(1080);
                        monitors.push(Monitor { name, width, height });
                    }
                }
            }
        }
    }

    Some(monitors)
}
