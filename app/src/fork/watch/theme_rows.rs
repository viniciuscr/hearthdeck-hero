//! The Customize panel in the Watch space: its own groups, then the theme's; the
//! cards that belong to games are hidden.
//!
//! - **Tabs** are the space's pages, which are the person's and not the theme's:
//!   the panel's own groups edit them ([`super::pages`]).
//! - **Hero** is editable: its two game-worded lines say watch facts instead
//!   (`CollectionView::console_facts` / `console_stats`).
//! - **Shelves** stay locked: the home's rows are the person's too (`homeRails`),
//!   so a theme's shelves would be a second, invisible owner of the same screen.
//! - **Menu** stays locked: its entries are the shell's and Watch has no
//!   stores, downloads or emulators to put in them.
//! - **Game page** stays locked: a film page is fork-owned (`watch_page.rs`) and
//!   reads none of `theme.game_page`.

use heronite_data::console_theme::ConsoleTheme;
use heronite_i18n::tr;

use crate::collection::Space;
use crate::console::list::Row;
use crate::console::theme_rows::{Card, Ctx, PANEL};

/// The space the editor is in, and whether `card` is game-only.
pub fn locked_in(space: Space, card: Card) -> bool {
    match space {
        Space::Games => false,
        Space::Watch => matches!(card, Card::Menu | Card::GamePage | Card::Shelves | Card::Tabs),
        // Its tabs and shelves are the theme's, as the games' are.
        Space::Youtube => matches!(card, Card::Menu | Card::GamePage),
    }
}

/// The groups the space puts before the theme's.
const PAGE_GROUPS: usize = 2;

fn own_groups(space: Space) -> usize {
    if space == Space::Watch {
        PAGE_GROUPS
    } else {
        0
    }
}

/// The panel's groups in `space`, by name.
pub fn groups(space: Space) -> Vec<&'static str> {
    let theirs = PANEL.iter().map(|(name, _)| tr(name));
    match space {
        Space::Games | Space::Youtube => theirs.collect(),
        // What is left of "Screens" without the tabs and shelves is the theme.
        Space::Watch => [tr!("This page"), tr!("Pages"), tr!("Theme")].into_iter().chain(theirs.skip(1)).collect(),
    }
}

/// The rows of the panel's group `group`.
pub fn group_rows(group: usize, cx: &Ctx) -> Vec<Row> {
    match group.checked_sub(own_groups(cx.data.space)) {
        Some(theirs) => {
            let mut rows = crate::console::theme_rows::group_rows(theirs, cx);
            // A video has no page to open: A plays it.
            if cx.data.space == Space::Youtube {
                rows.retain(|row| row.id != "nav.a_button");
            }
            rows
        }
        None if group == 0 => super::pages::page_rows(cx),
        None => super::pages::pages_rows(cx),
    }
}

/// What the Theme row calls a theme that was changed. In Watch it says which one,
/// so a change does not read as another theme.
pub fn changed_name(space: Space, base: Option<&ConsoleTheme>) -> String {
    match base {
        Some(base) if space.watches() => tr!("{name} (changed)", name = tr(&base.name)),
        _ => tr!("Customised").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::theme_rows::Data;
    use crate::fork::watch::prefs::own_theme;
    use crate::fork::watch::space_theme::present;
    use heronite_data::console_theme::{presets, ConsolePrefs};

    #[test]
    fn selecting_a_preset_in_watch_is_not_edited() {
        let mut prefs = ConsolePrefs { theme: own_theme(), based_on: "hearthdeck-watch".into(), ..Default::default() };
        prefs.theme = present(own_theme(), Space::Watch);
        assert!(!crate::console::theme_rows::is_edited_for(Space::Watch, &prefs, &crate::console::theme_rows::Data::default()));
    }

    #[test]
    fn the_panel_opens_on_the_page_in_watch_and_as_it_was_in_games() {
        assert_eq!(groups(Space::Games).len(), PANEL.len());
        assert_eq!(groups(Space::Watch)[..3], ["This page", "Pages", "Theme"]);
        assert_eq!(groups(Space::Watch).len(), PANEL.len() + PAGE_GROUPS);
        let data = Data {
            space: Space::Watch,
            watch: crate::fork::watch::pages::Panel { page: "all".into(), ..Default::default() },
            ..Default::default()
        };
        let mut prefs = ConsolePrefs::default();
        crate::fork::watch::prefs::reset(&mut prefs);
        let has = |group, id: &str| group_rows(group, &Ctx { prefs: &prefs, data: &data }).iter().any(|row| row.id.as_ref() == id);
        assert!(has(0, "page.layout"));
        assert!(has(1, "pages.1"));
        assert!(has(2, "theme.use"));
    }

    #[test]
    fn a_theme_style_hint_is_not_an_edit() {
        let mut prefs =
            ConsolePrefs { theme: present(own_theme(), Space::Watch), based_on: "hearthdeck-watch".into(), ..Default::default() };
        prefs.theme.extra.insert("watchPage".into(), serde_json::json!({ "style": "poster" }));
        assert!(
            !crate::console::theme_rows::is_edited_for(Space::Watch, &prefs, &crate::console::theme_rows::Data::default()),
            "the film page's hint is not a layout edit"
        );
    }

    #[test]
    fn watch_hides_only_the_game_cards() {
        for card in [Card::Menu, Card::GamePage, Card::Shelves, Card::Tabs] {
            assert!(locked_in(Space::Watch, card), "{card:?} is not lockable in Watch");
            assert!(!locked_in(Space::Games, card), "{card:?} is hidden in Games");
        }
        for card in [Card::Theme, Card::Hero, Card::Background, Card::Interface, Card::Colours, Card::Controls, Card::Covers] {
            assert!(!locked_in(Space::Watch, card), "{card:?} should stay editable in Watch");
        }
    }

    #[test]
    fn upstream_presets_are_still_part_of_the_theme_list() {
        let all = presets::all();
        assert!(all.len() >= 6, "the built-in theme registry lost themes");
        for id in ["minimal", "cinema", "pulse", "arcade", "hub", "living-room"] {
            assert!(all.iter().any(|theme| theme.id == id), "{id} is missing from the presets");
        }
        let list = crate::console::theme_rows::theme_list(&crate::console::theme_rows::Data::default());
        assert!(list.len() >= 6, "the Theme picker lost the built-in themes");
    }
}
