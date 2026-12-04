use super::*;

pub(super) fn format_monitor_short_label(
    language: Language,
    active: u32,
    monitors: &[MonitorInfo],
) -> String {
    if active == ALL_MONITORS_INDEX {
        text!(language, AllDisplays).to_string()
    } else if monitors.len() > 1 {
        text!(language, DisplayIndexOf, active + 1, monitors.len())
    } else {
        text!(language, DisplayIndex, active + 1)
    }
}

pub(super) fn set_tray_language(tray: &SystemTray, language: Language) {
    tray.set_menu_labels(
        text!(language, TrayOpen),
        text!(language, TrayCopyId),
        text!(language, TrayQuit),
    );
}

pub(super) fn format_monitor_long_label(
    language: Language,
    idx: u32,
    monitors: &[MonitorInfo],
) -> String {
    if idx == ALL_MONITORS_INDEX {
        return text!(language, AllDisplaysWide).to_string();
    }
    if let Some(m) = monitors.iter().find(|monitor| monitor.index == idx) {
        let name = truncate_str(&m.name, 16);
        text!(
            language,
            DisplayDetails,
            m.index + 1,
            name,
            m.width,
            m.height,
            if m.is_primary {
                text!(language, PrimarySuffix)
            } else {
                ""
            }
        )
    } else {
        text!(language, DisplayIndex, idx + 1)
    }
}

pub(super) fn non_empty_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

pub(super) fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

pub(super) fn group_temp_code(code: &str) -> String {
    match (code.get(0..4), code.get(4..8)) {
        (Some(a), Some(b)) => format!("{a} {b}"),
        _ => code.to_string(),
    }
}

pub(super) fn clamp_chars(s: &mut String, max: usize) {
    if let Some((idx, _)) = s.char_indices().nth(max) {
        s.truncate(idx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_temp_code_handles_short_and_eight_char_codes() {
        assert_eq!(group_temp_code("12345678"), "1234 5678");
        assert_eq!(group_temp_code("abc"), "abc");
        assert_eq!(group_temp_code("中文测试"), "中文测试");
    }

    #[test]
    fn clamp_chars_preserves_utf8_boundaries() {
        let mut s = "你好世界测试".to_string();
        clamp_chars(&mut s, 4);
        assert_eq!(s, "你好世界");
        clamp_chars(&mut s, 10);
        assert_eq!(s, "你好世界");
    }

    #[test]
    fn monitor_label_keeps_native_display_index_after_permission_filtering() {
        let monitors = vec![MonitorInfo {
            index: 1,
            name: "External display".into(),
            left: 1920,
            top: 0,
            width: 1280,
            height: 720,
            is_primary: false,
        }];
        let label = format_monitor_long_label(Language::English, 1, &monitors);
        assert!(label.contains("Display 2") && label.contains("1280×720"));
    }
}
