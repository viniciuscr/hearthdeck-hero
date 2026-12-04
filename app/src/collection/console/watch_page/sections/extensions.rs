//! The film page's extension blocks: the values an extension published for the
//! title, drawn as a small block titled with the extension's name.
//!
//! Fork-owned (F-025). Upstream's game page gets these through its widgets; our
//! page is fork-owned, so it reads the same published data ([`ExtThemeData`])
//! directly — the values `$ext.*` sees for this title — and leaves the drawing
//! to upstream's own `ext_data_rows`.

use gpui_kit::*;
use heronite_themes::ExtThemeData;

use crate::console::kit::u;
use crate::theme;

/// The extensions that published a value for the title, in their order: the
/// ones it installed, with a key of theirs that holds a text, a number or a
/// switch. A list or an object is not a line, and a colour styles the page
/// rather than being printed on it.
pub(in crate::collection::console::watch_page) fn published(data: &ExtThemeData) -> Vec<&str> {
    data.installed
        .iter()
        .map(String::as_str)
        .filter(|ext| {
            let prefix = format!("{ext}.");
            data.game
                .iter()
                .chain(data.global.iter())
                .any(|(key, value)| key.strip_prefix(&prefix).is_some_and(|short| !short.is_empty() && is_scalar(value)))
        })
        .collect()
}

fn is_scalar(value: &serde_json::Value) -> bool {
    matches!(value, serde_json::Value::String(_) | serde_json::Value::Bool(_) | serde_json::Value::Number(_))
}

/// The blocks a title's page draws, one per extension with a value for it.
pub(in crate::collection::console::watch_page) fn ext_data_sections(key: &str) -> Vec<AnyElement> {
    let Some(data) = crate::services::extensions::theme_data(Some(key)) else { return Vec::new() };
    published(&data)
        .into_iter()
        .filter_map(|ext_id| {
            let rows = crate::collection::grid::ext_data_rows(ext_id, Some(&data))?;
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .child(div().text_size(u(13.)).text_color(theme::text_dim()).child(crate::ui::hui::ext_display_name(ext_id)))
                    .child(rows)
                    .into_any_element(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::published;
    use core::prelude::v1::test;
    use heronite_themes::ExtThemeData;

    #[test]
    fn only_the_extensions_with_a_value_for_the_title_get_a_block() {
        let mut data = ExtThemeData::default();
        for ext in ["steam-news", "quiet", "lister"] {
            data.installed.insert(ext.to_owned());
        }
        data.game.insert("steam-news.headline".into(), serde_json::json!("Patch 1.2"));
        data.game.insert("quiet.nested.value".into(), serde_json::json!("still a line"));
        data.global.insert("lister.rows".into(), serde_json::json!([1, 2]));
        assert_eq!(
            published(&data),
            ["quiet", "steam-news"],
            "a list is not a line; a dotted key and a game value are, and the order is the installed one"
        );
    }

    #[test]
    fn a_colour_is_not_a_line_either() {
        let mut data = ExtThemeData::default();
        data.installed.insert("palette".to_owned());
        data.colors.insert("palette.accent".into(), "#ff8800".into());
        assert!(published(&data).is_empty(), "a colour styles the page, it is not a value to print");
    }
}
