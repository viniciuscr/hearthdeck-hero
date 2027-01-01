//! The film page's extension sections: the Focus widgets the extensions offer
//! for the title, built live by upstream's widget host (`build_ext_widgets`),
//! framed with the console's own title row, and ordered by the person's
//! placement or the widget's `default_anchor` (`theme::ext_sections`).
//!
//! Fork-owned (F-025). Extensions that publish values but bring no Focus widget
//! keep the old block of their published values (upstream's `grid::ext_data_rows`,
//! its own `$ext.*` read), at the end.

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{Block, Section, Sections};
use heronite_ext::manifest::WidgetTarget;
use heronite_themes::layout::LayoutNode;
use heronite_themes::ExtThemeData;

use crate::collection::data::focus_vm;
use crate::collection::grid::ExtWidgetPart;
use crate::collection::theme_layout::Contents;
use crate::collection::CollectionView;
use crate::console::kit::u;
use crate::theme;

/// Where an extension's Focus widget goes in the film page's Details tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::collection::console::watch_page) enum Slot {
    /// Before every section of the page (`after` before them all).
    Before,
    AfterOverview,
    AfterImages,
    AfterFacts,
    End,
}

impl Slot {
    const COUNT: usize = 5;

    fn index(self) -> usize {
        self as usize
    }
}

/// The extension sections by [`Slot`], in the order the person sees them.
#[derive(Default)]
pub(in crate::collection::console::watch_page) struct WatchExtSections {
    slots: [Vec<AnyElement>; Slot::COUNT],
}

impl WatchExtSections {
    fn push(&mut self, slot: Slot, element: AnyElement) {
        self.slots[slot.index()].push(element);
    }

    pub(in crate::collection::console::watch_page) fn take(&mut self, slot: Slot) -> Vec<AnyElement> {
        std::mem::take(&mut self.slots[slot.index()])
    }
}

/// Where a widget anchored after `after` lands in the film page's own order.
/// The game's sections map to the nearest film-page section: Overview and
/// Details are the page's own; Screenshots/Media are its stills; everything
/// else (and the default, Achievements) is at the end.
fn slot_of(after: Option<Section>) -> Slot {
    match after {
        None => Slot::Before,
        Some(Section::Overview) => Slot::AfterOverview,
        Some(Section::Screenshots | Section::Media) => Slot::AfterImages,
        // A film has no How Long To Beat block: what sits after it follows the facts.
        Some(Section::Details | Section::Hltb) => Slot::AfterFacts,
        Some(_) => Slot::End,
    }
}

/// One extension block in the film page's console style.
fn block(title: SharedString, body: AnyElement, actions: Vec<AnyElement>) -> AnyElement {
    let title = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(u(8.))
        .child(div().min_w_0().text_size(u(13.)).text_color(theme::text_dim()).child(title))
        .children(actions);
    div().flex().flex_col().gap(u(8.)).min_w_0().child(title).child(body).into_any_element()
}

fn widget_block(part: ExtWidgetPart) -> AnyElement {
    block(part.title, part.body, part.actions)
}

impl CollectionView {
    /// The Focus widgets for the title `key`, by their ids.
    fn watch_widgets(&self, key: &str, cx: &mut Context<Self>) -> HashMap<String, ExtWidgetPart> {
        let offered = crate::ui::hui::cached_manifests()
            .iter()
            .any(|manifest| manifest.contributes.widgets.iter().any(|widget| widget.targets.contains(&WidgetTarget::Focus)));
        let Some(lib) = self.lib.as_ref().filter(|_| offered) else { return HashMap::new() };
        let Some(title) = lib.get(key) else { return HashMap::new() };
        let vm = focus_vm(lib, &self.wiki, title, false, self.space);
        // A widget may take the place of a panel of the game page. This page has
        // none of those, which is what an empty layout says.
        let no_panels = LayoutNode::Spacer { flex: 0. };
        self.build_ext_widgets(WidgetTarget::Focus, &vm, Some((&no_panels, false)), cx).apply_to_theme(
            &Contents::default(),
            &HashMap::new(),
            &mut HashMap::new(),
        )
    }

    /// The extension sections for the title `key`, placed by the person's
    /// Settings → Appearance → Game sections order or by each widget's
    /// `default_anchor`; hidden Focus widgets are left out (`build_ext_widgets`).
    pub(in crate::collection::console::watch_page) fn watch_ext_sections(&self, key: &str, cx: &mut Context<Self>) -> WatchExtSections {
        let mut out = WatchExtSections::default();
        let mut parts = self.watch_widgets(key, cx);
        if !parts.is_empty() {
            let places = theme::ext_sections();
            let sections = Sections::DEFAULT;
            let ids: Vec<String> = parts.keys().cloned().collect();
            for block in places.blocks(&sections, &ids) {
                let Block::Ext(id) = block else { continue };
                let slot = slot_of(places.after(&id));
                if let Some(part) = parts.remove(&id) {
                    out.push(slot, widget_block(part));
                }
            }
        }
        // Extensions that publish values without a Focus widget have no
        // upstream widget to draw: keep their old block at the end.
        if let Some(data) = crate::services::extensions::theme_data(Some(key)) {
            let manifests = crate::ui::hui::cached_manifests();
            // A Focus widget's published values are already drawn by upstream's
            // widget host (live, or as its fallback), so do not repeat them.
            let has_focus_widget = |ext_id: &str| {
                manifests.iter().any(|manifest| {
                    manifest.id == ext_id && manifest.contributes.widgets.iter().any(|w| w.targets.contains(&WidgetTarget::Focus))
                })
            };
            for ext_id in published(&data).into_iter().filter(|id| !has_focus_widget(id)) {
                let Some(rows) = crate::collection::grid::ext_data_rows(ext_id, Some(&data)) else { continue };
                let title = SharedString::from(crate::ui::hui::ext_display_name(ext_id));
                out.push(Slot::End, block(title, rows, Vec::new()));
            }
        }
        out
    }
}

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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{published, slot_of, Slot};
    use heronite_data::appearance::Section;
    use heronite_themes::ExtThemeData;

    #[test]
    fn only_the_extensions_with_a_value_for_the_title_get_a_block() {
        let mut data = ExtThemeData::default();
        for ext in ["steam-news", "quiet", "lister"] {
            Arc::make_mut(&mut data.installed).insert(ext.to_owned());
        }
        data.game.insert("steam-news.headline".into(), serde_json::json!("Patch 1.2"));
        data.game.insert("quiet.nested.value".into(), serde_json::json!("still a line"));
        Arc::make_mut(&mut data.global).insert("lister.rows".into(), serde_json::json!([1, 2]));
        assert_eq!(
            published(&data),
            ["quiet", "steam-news"],
            "a list is not a line; a dotted key and a game value are, and the order is the installed one"
        );
    }

    #[test]
    fn a_colour_is_not_a_line_either() {
        let mut data = ExtThemeData::default();
        Arc::make_mut(&mut data.installed).insert("palette".to_owned());
        Arc::make_mut(&mut data.colors).insert("palette.accent".into(), "#ff8800".into());
        assert!(published(&data).is_empty(), "a colour styles the page, it is not a value to print");
    }

    #[test]
    fn an_anchor_lands_on_the_film_pages_own_sections() {
        assert_eq!(slot_of(None), Slot::Before);
        assert_eq!(slot_of(Some(Section::Overview)), Slot::AfterOverview);
        assert_eq!(slot_of(Some(Section::Screenshots)), Slot::AfterImages);
        assert_eq!(slot_of(Some(Section::Media)), Slot::AfterImages);
        assert_eq!(slot_of(Some(Section::Details)), Slot::AfterFacts);
        for section in [Section::Links, Section::Achievements, Section::Timeline, Section::Related] {
            assert_eq!(slot_of(Some(section)), Slot::End, "{section:?}");
        }
    }
}
