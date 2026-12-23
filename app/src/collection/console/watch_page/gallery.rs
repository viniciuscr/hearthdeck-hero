//! The Images card of the film page: a grid of the title's stills, and the one
//! it opens over the whole window.
//!
//! Fork-owned (`docs/WATCH-PAGE.md`). The games' screenshots work the same way
//! (`console/game/hero.rs`), but those are files on the disk; a title's stills
//! are addresses its metadata names, so they load through the picture loader.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_images::{ImageRef, Variant};

use super::{grid_in, GRID_EDGE, RAIL_GAP, RAIL_ROW_GAP};
use crate::collection::watch_playback::Pane;
use crate::collection::CollectionView;
use crate::console::kit::{self, u};
use crate::console::pointer::{self, Clickable};
use crate::console::{hint, motion, Btn, Pad};
use crate::icons::Icon;
use crate::theme;

/// The width a still of the grid aims for, design px: three to a row on a page
/// as wide as Tabs', two beside the title's list.
pub(super) const PICTURE_W: f32 = 340.;
/// The widest picture the viewer asks for, device px.
const VIEWER_MAX_W: f32 = 1920.;

/// The still ◀ or ▶ shows after `at` of `len`, around the ends.
pub(super) fn beside(at: usize, len: usize, forward: bool) -> usize {
    let len = len.max(1);
    let at = at.min(len - 1);
    if forward {
        (at + 1) % len
    } else {
        (at + len - 1) % len
    }
}

impl CollectionView {
    /// The Images card: every still the source knows, in rows that fill the
    /// card. A press (or a click) on one opens it over the window.
    pub(super) fn watch_gallery(&mut self, images: &[String], room: f32, cx: &mut Context<Self>) -> AnyElement {
        let shape = grid_in(room, PICTURE_W);
        let focus = self.watch_rail_focus(images.len());
        let on_card = self.watch_pane() == Pane::Card;
        let mut grid = div()
            .id("console-watch-images")
            .flex()
            .flex_col()
            .items_center()
            .gap(u(RAIL_ROW_GAP))
            .p(u(GRID_EDGE))
            .overflow_y_scroll()
            .track_scroll(self.console.game.about.handle());
        for (row, urls) in images.chunks(shape.columns).enumerate() {
            let mut line = div().flex_none().w(u(shape.line_w())).flex().gap(u(RAIL_GAP));
            for (in_row, url) in urls.iter().enumerate() {
                let index = row * shape.columns + in_row;
                line = line.child(self.watch_picture(index, url, shape.tile, on_card && index == focus, cx));
            }
            grid = grid.child(line);
        }
        grid.flex_1().min_h_0().into_any_element()
    }

    /// One still of the grid at `w` design px, 16:9, framed like the games'
    /// screenshots while the pad is on it.
    fn watch_picture(&mut self, index: usize, url: &str, w: f32, focused: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let h = w * 9. / 16.;
        let still = self.episode_still(url, w, h, kit::scale());
        div()
            .id(("watch-image", index))
            .flex_none()
            .w(u(w))
            .h(u(h))
            .rounded(u(12.))
            .overflow_hidden()
            .bg(kit::ink(0.08))
            .border_3()
            .border_color(if focused { theme::console_focus().into() } else { transparent_black() })
            .when(focused, |d| d.shadow(kit::shadow(0.5, 8., 24.)))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, self.watch_card_click(index, cx))
            .children(still.map(|still| img(still).size_full().rounded(u(9.)).object_fit(ObjectFit::Cover)))
    }

    /// A click on card `index` of the grid on screen: the pad's focus goes there
    /// and A is pressed, so a click opens exactly what the press would.
    pub(super) fn watch_card_click(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.watch_focus_pane(Pane::Card);
            this.watch_set_rail(index);
            pointer::press([Pad::A], window, cx);
            cx.notify();
        })
    }

    /// The open still over the whole window; `None` while the gallery is closed.
    pub(super) fn watch_viewer_layer(&mut self, images: &[String], window: &Window) -> Option<AnyElement> {
        let at = self.watch_viewer()?.min(images.len().checked_sub(1)?);
        let width = (f32::from(crate::ui::content_size(window).width) * window.scale_factor()).min(VIEWER_MAX_W);
        let (w, h) = (width.round() as u32, (width * 9. / 16.).round() as u32);
        let mut load = |url: &str, priority: i32| {
            let id: SharedString = format!("still:{url}:{w}x{h}").into();
            let chain = ImageRef::Url(url.to_owned());
            let source = self.images.get_or_request(&id, || vec![chain], w, h, Variant::Cover, priority).map(ImageSource::Render);
            (source, self.images.is_failed(&id))
        };
        let picture = match load(&images[at], 400) {
            (Some(source), _) => img(source).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            (None, true) => crate::ui::icon(Icon::Warning, u(28.), theme::white_a(0.7)).into_any_element(),
            (None, false) => crate::ui::icon(Icon::FaSpinner, u(28.), theme::white_a(0.7))
                .with_animation(
                    "watch-viewer-loading",
                    Animation::new(std::time::Duration::from_secs(1)).repeat().with_max_fps(30.),
                    |icon, t| icon.with_transformation(Transformation::rotate(percentage(t))),
                )
                .into_any_element(),
        };
        // The next one is on its way before ▶ asks for it.
        if images.len() > 1 {
            load(&images[beside(at, images.len(), true)], 100);
        }
        let arrow = |icon: Icon, pad: Pad| {
            div()
                .flex_none()
                .size(u(52.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::white_a(0.1))
                .cursor_pointer()
                .on_pads([pad])
                .child(crate::ui::icon(icon, u(24.), theme::white_a(0.85)))
        };
        let many = images.len() > 1;
        let mut hints = vec![hint(Btn::B, tr!("Close"))];
        if many {
            hints.insert(0, hint(Btn::LeftRight, tr!("Browse")));
        }
        let layer = div()
            .relative()
            .size_full()
            .bg(theme::black_a(0.94))
            // A click beside the arrows closes it, as on the games' store page.
            .on_pads([Pad::B])
            .child(
                div()
                    .size_full()
                    .px(u(30.))
                    .pt(u(36.))
                    .pb(u(92.))
                    .flex()
                    .items_center()
                    .gap(u(20.))
                    .when(many, |d| d.child(arrow(Icon::ChevronLeft, Pad::Left)))
                    .child(div().flex_1().min_w_0().h_full().flex().items_center().justify_center().child(picture))
                    .when(many, |d| d.child(arrow(Icon::ChevronRight, Pad::Right))),
            )
            .child(
                div()
                    .absolute()
                    .bottom(u(62.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(u(14.))
                    .text_color(theme::white_a(0.78))
                    .child(format!("{}/{}", at + 1, images.len())),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(kit::hint_bar(&hints).bg(transparent_black()).border_color(transparent_black())),
            );
        Some(kit::window_layer(window, motion::fade_in("watch-viewer", layer, 180)))
    }

    /// While a still is open every press is for it: ◀ ▶ browse (the wheel and
    /// the bumpers too), A / B close. `false` when none is open.
    pub(super) fn watch_viewer_pad(&mut self, images: usize, pad: Pad, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.watch_viewer() else { return false };
        if images == 0 {
            self.watch_view_image(None);
            return false;
        }
        let next = match pad {
            Pad::Left | Pad::LB | Pad::ScrollUp => Some(beside(at, images, false)),
            Pad::Right | Pad::RB | Pad::ScrollDown => Some(beside(at, images, true)),
            Pad::A | Pad::B => None,
            _ => return true,
        };
        self.watch_view_image(next);
        // The grid under it follows, so closing lands on the still last seen.
        if let Some(next) = next {
            self.watch_set_rail(next);
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_walks_the_stills_around_the_ends() {
        assert_eq!(beside(0, 4, true), 1);
        assert_eq!(beside(3, 4, true), 0);
        assert_eq!(beside(0, 4, false), 3);
        assert_eq!(beside(9, 4, false), 2, "a focus past the end counts as the last one");
        assert_eq!(beside(0, 1, true), 0, "a single still has nothing beside it");
    }
}
