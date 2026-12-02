//! Znga as an agent: its three pages on the rail, Watches, Actions and
//! Knowledge (REQ-ZAGENT-001). Which page is open, and where each rail
//! item goes. Drawing is in [`super::agent_ui`].

use egui::{Rect, Vec2, vec2};

/// The rail's row height and button size (`ui::rail`'s private constants).
pub const RAIL_CELL: f32 = 48.0;
pub const RAIL_PLATE: f32 = 36.0;

/// One of Znga's agent pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Watches,
    Actions,
    Knowledge,
}

impl Page {
    pub const ALL: [Page; 3] = [Page::Watches, Page::Actions, Page::Knowledge];

    pub fn label(self) -> &'static str {
        match self {
            Page::Watches => "Watches",
            Page::Actions => "Actions",
            Page::Knowledge => "Knowledge",
        }
    }

    pub fn icon(self) -> crate::theme::Icon {
        match self {
            Page::Watches => crate::theme::Icon::Eye,
            Page::Actions => crate::theme::Icon::ListChecks,
            Page::Knowledge => crate::theme::Icon::FileText,
        }
    }
}

/// The rail items: all three with Znga on, none with it off
/// (REQ-ZAGENT-001.A1).
pub fn items(enabled: bool) -> &'static [Page] {
    if enabled { &Page::ALL } else { &[] }
}

/// How many rail cells Znga takes under Calls: its own button, and its
/// three items while it is on. The extras' buttons stack after them.
pub fn cells(enabled: bool) -> usize {
    1 + items(enabled).len()
}

/// Where the `n`th button under Znga's own goes, given where the rail drew
/// Calls and Starred: under Calls, or above Starred while the chat list is
/// hidden. `None` when it would cover the rail's own buttons, as in a
/// short window (REQ-ZAGENT-001.A4).
pub fn slot(calls: Rect, starred: Rect, list_hidden: bool, n: usize) -> Option<Rect> {
    let step = RAIL_CELL * (1 + n) as f32;
    let center = if list_hidden {
        starred.center() - vec2(0.0, step)
    } else {
        calls.center() + vec2(0.0, step)
    };
    let rect = Rect::from_center_size(center, Vec2::splat(RAIL_PLATE));
    let clear = if list_hidden {
        rect.top() > calls.bottom() + RAIL_CELL
    } else {
        rect.bottom() + 4.0 < starred.top()
    };
    clear.then_some(rect)
}

/// The space an open page takes: everything right of the rail, where the
/// chat list and the conversation go.
pub fn page_rect(calls: Rect, screen: Rect) -> Rect {
    Rect::from_min_max(
        egui::pos2(calls.center().x + RAIL_CELL / 2.0, screen.top()),
        screen.max,
    )
}

/// Which page is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pages {
    open: Option<Page>,
}

impl Pages {
    pub fn open(&self) -> Option<Page> {
        self.open
    }

    /// Opens `page`, closing any other: only its item is lit
    /// (REQ-ZAGENT-001.A2).
    pub fn show(&mut self, page: Page) {
        self.open = Some(page);
    }

    /// Back to the chats: Chats, another rail destination, Escape, or
    /// Znga's own button.
    pub fn leave(&mut self) {
        self.open = None;
    }

    pub fn lit(&self, page: Page) -> bool {
        self.open == Some(page)
    }

    /// A page shows only while Znga is on and the window shows chats.
    pub fn showing(&self, enabled: bool, chats: bool) -> Option<Page> {
        self.open.filter(|_| enabled && chats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn rail(height: f32) -> (Rect, Rect) {
        let calls = Rect::from_center_size(pos2(24.0, 120.0), Vec2::splat(RAIL_PLATE));
        let starred = Rect::from_center_size(pos2(24.0, height - 100.0), Vec2::splat(RAIL_PLATE));
        (calls, starred)
    }

    /// REQ-ZAGENT-001.A1
    #[test]
    fn req_zagent_001_a1() {
        assert_eq!(
            items(true),
            &[Page::Watches, Page::Actions, Page::Knowledge]
        );
        assert!(items(false).is_empty());
        assert_eq!(cells(true), 4, "Znga's button and its three items");
        assert_eq!(cells(false), 1);
        // Below Znga's button, in order.
        let (calls, starred) = rail(900.0);
        let znga = slot(calls, starred, false, 0).unwrap();
        let watches = slot(calls, starred, false, 1).unwrap();
        let knowledge = slot(calls, starred, false, 3).unwrap();
        assert!(watches.top() > znga.bottom());
        assert!(knowledge.top() > watches.bottom());
    }

    /// REQ-ZAGENT-001.A2
    #[test]
    fn req_zagent_001_a2() {
        let mut pages = Pages::default();
        assert_eq!(pages.showing(true, true), None);
        pages.show(Page::Actions);
        assert!(pages.lit(Page::Actions));
        assert!(!pages.lit(Page::Watches) && !pages.lit(Page::Knowledge));
        pages.show(Page::Knowledge);
        assert_eq!(
            Page::ALL.iter().filter(|p| pages.lit(**p)).count(),
            1,
            "only one item is lit"
        );
        assert_eq!(pages.showing(true, true), Some(Page::Knowledge));
        assert_eq!(pages.showing(false, true), None, "Znga off");
        assert_eq!(pages.showing(true, false), None, "Settings or Calls");
        pages.leave();
        assert_eq!(pages.open(), None, "Chats or Escape returns to the chats");
        // The page fills what is right of the rail.
        let (calls, _) = rail(900.0);
        let screen = Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 900.0));
        let page = page_rect(calls, screen);
        assert!(page.left() >= calls.right() && page.right() == 1200.0);
    }

    /// REQ-ZAGENT-001.A4
    #[test]
    fn req_zagent_001_a4() {
        // A tall window has room for all four; a short one drops what
        // would cover Starred, never drawing over it.
        let (calls, starred) = rail(900.0);
        assert!((0..4).all(|n| slot(calls, starred, false, n).is_some()));
        let (calls, starred) = rail(420.0);
        let fitting: Vec<_> = (0..4)
            .filter_map(|n| slot(calls, starred, false, n))
            .collect();
        assert!(fitting.len() < 4);
        assert!(fitting.iter().all(|r| r.bottom() < starred.top()));
        // With the list hidden they stack up from Starred, never over Calls.
        let hidden: Vec<_> = (0..4)
            .filter_map(|n| slot(calls, starred, true, n))
            .collect();
        assert!(hidden.iter().all(|r| r.top() > calls.bottom()));
    }
}
