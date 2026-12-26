//! The layout of a panel's content: the banners, and the session below them.
//!
//! In fullscreen the header slides in over the content. The banners must stay in
//! view then (#329, #350), and the session must not change size, which would resize
//! a remote desktop. So the session always keeps its place below the banners, and
//! only the banners move down, over the session, by the height of the header.

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

mod imp {
    use std::cell::Cell;

    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use gtk4::{glib, graphene, gsk};

    #[derive(Default)]
    pub struct PanelLayout {
        /// How far the banners are moved down, in pixels.
        pub(super) offset: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PanelLayout {
        const NAME: &'static str = "RustConnPanelLayout";
        type Type = super::PanelLayout;
        type ParentType = gtk4::LayoutManager;
    }

    impl ObjectImpl for PanelLayout {}

    impl LayoutManagerImpl for PanelLayout {
        fn request_mode(&self, _widget: &gtk4::Widget) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk4::Widget,
            orientation: gtk4::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some((session, banners)) = children(widget) else {
                return (0, 0, -1, -1);
            };
            let (session_min, session_nat, ..) = session.measure(orientation, for_size);
            let (banners_min, banners_nat, ..) = banners.measure(orientation, for_size);
            if orientation == gtk4::Orientation::Vertical {
                (session_min + banners_min, session_nat + banners_nat, -1, -1)
            } else {
                (
                    session_min.max(banners_min),
                    session_nat.max(banners_nat),
                    -1,
                    -1,
                )
            }
        }

        fn allocate(&self, widget: &gtk4::Widget, width: i32, height: i32, _baseline: i32) {
            let Some((session, banners)) = children(widget) else {
                return;
            };
            let at = |y: i32| {
                #[expect(clippy::cast_precision_loss, reason = "a position in a window")]
                let point = graphene::Point::new(0.0, y as f32);
                Some(gsk::Transform::new().translate(&point))
            };
            let banners_height = banners.measure(gtk4::Orientation::Vertical, width).1;
            session.allocate(width, height - banners_height, -1, at(banners_height));
            banners.allocate(width, banners_height, -1, at(self.offset.get()));
        }
    }

    /// The session, then the banners, which are drawn over it.
    fn children(panel: &gtk4::Widget) -> Option<(gtk4::Widget, gtk4::Widget)> {
        panel.first_child().zip(panel.last_child())
    }
}

glib::wrapper! {
    /// Lays out a panel's session and banners; see the module documentation.
    pub struct PanelLayout(ObjectSubclass<imp::PanelLayout>)
        @extends gtk4::LayoutManager;
}

impl PanelLayout {
    /// A panel with `banners` above `session`, and its layout.
    pub(super) fn panel(
        session: &impl IsA<gtk4::Widget>,
        banners: &impl IsA<gtk4::Widget>,
    ) -> (gtk4::Box, Self) {
        let layout: Self = glib::Object::new();
        let panel = gtk4::Box::builder().layout_manager(&layout).build();
        panel.append(session);
        panel.append(banners);
        (panel, layout)
    }

    /// Moves the banners `offset` pixels down. The session stays where it is.
    pub(super) fn set_offset(&self, offset: i32) {
        if self.imp().offset.replace(offset) == offset {
            return;
        }
        // Not from inside the layout pass that changed the header's height, which
        // would drop the request.
        let panel = self.widget().map(|panel| panel.downgrade());
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            if let Some(panel) = panel.as_ref().and_then(glib::WeakRef::upgrade) {
                panel.queue_allocate();
            }
            glib::ControlFlow::Break
        });
    }
}
