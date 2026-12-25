//! The layout manager of every banner, so a wrapped banner gets its full height.
//!
//! `adw::ToolbarView` before libadwaita 1.7 asks its top bars how tall they are
//! without saying how wide they will be. A banner answers for one line, so in a
//! narrow window, where its text wraps and its button moves below, it was given
//! too little room and drew over the tab bar under it.
//!
//! This layout answers that question for the width the banner has. The width is
//! known only once the banner has been laid out, so a change of width that
//! changes the height asks for one more layout pass.
//!
//! From libadwaita 1.7 on the width is always given and this passes it through.

// ponytail: works around `adw::ToolbarView` before libadwaita 1.7; delete this
// module and its use in `toast::plain_banner` once 1.7 is the minimum version.

use gtk4::glib;

mod imp {
    use std::cell::Cell;

    use gtk4::glib;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct BannerLayout {
        /// The width of the last layout, 0 before the first one. Only a new
        /// width asks for another pass, so this cannot loop.
        last_width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BannerLayout {
        const NAME: &'static str = "RustConnBannerLayout";
        type Type = super::BannerLayout;
        type ParentType = gtk4::LayoutManager;
    }

    impl ObjectImpl for BannerLayout {}

    impl LayoutManagerImpl for BannerLayout {
        fn request_mode(&self, _widget: &gtk4::Widget) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk4::Widget,
            orientation: gtk4::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else {
                return (0, 0, -1, -1);
            };
            let width = self.last_width.get();
            let for_size =
                if orientation == gtk4::Orientation::Vertical && for_size < 0 && width > 0 {
                    width
                } else {
                    for_size
                };
            child.measure(orientation, for_size)
        }

        fn allocate(&self, widget: &gtk4::Widget, width: i32, height: i32, baseline: i32) {
            let Some(child) = widget.first_child() else {
                return;
            };
            child.allocate(width, height, baseline, None);
            // The room asked for so far was that of the old width. The `height`
            // given here does not tell: GTK raises it to the child's minimum
            // even where the parent has less.
            let height_at = |width| child.measure(gtk4::Orientation::Vertical, width).1;
            let asked_for = match self.last_width.replace(width) {
                0 => -1,
                last => last,
            };
            if height_at(asked_for) != height_at(width) {
                // Not from inside the layout pass, which would drop the request.
                let widget = widget.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(widget) = widget.upgrade() {
                        widget.queue_resize();
                    }
                });
            }
        }
    }
}

glib::wrapper! {
    /// Lays out a banner's single child; see the module documentation.
    pub struct BannerLayout(ObjectSubclass<imp::BannerLayout>)
        @extends gtk4::LayoutManager;
}

impl Default for BannerLayout {
    fn default() -> Self {
        glib::Object::new()
    }
}

#[cfg(test)]
mod tests {
    use adw::prelude::*;
    use gtk4::glib;
    use libadwaita as adw;

    /// Runs the main loop until `done` or a two-second limit.
    fn settle(done: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !done() && start.elapsed() < std::time::Duration::from_secs(2) {
            glib::MainContext::default().iteration(false);
        }
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_wrapped_banner_does_not_cover_the_content() {
        if adw::init().is_err() {
            return;
        }
        let banner = crate::toast::plain_banner(
            "A long sentence that does not fit on one line of a narrow window, so it wraps",
        );
        banner.set_button_label(Some("Open Settings"));
        banner.set_revealed(true);
        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&banner);
        let content = gtk4::Label::new(Some("content"));
        toolbar_view.set_content(Some(&content));
        let window = gtk4::Window::builder()
            .default_width(1200)
            .default_height(500)
            .child(&toolbar_view)
            .build();
        window.present();

        // The room the toolbar view makes, against what the banner needs.
        let room = || toolbar_view.top_bar_height();
        let needed = |width: i32| banner.measure(gtk4::Orientation::Vertical, width).1;
        settle(|| banner.width() == 1200 && room() == needed(1200));
        let one_line = room();
        assert_eq!(one_line, needed(1200));

        window.set_default_size(360, 500);
        settle(|| banner.width() == 360 && room() == needed(360));
        assert!(needed(360) > one_line, "the banner has to wrap");
        assert_eq!(room(), needed(360));

        // Widening again gives the room back.
        window.set_default_size(1200, 500);
        settle(|| banner.width() == 1200 && room() == one_line);
        assert_eq!(room(), one_line);
    }
}
