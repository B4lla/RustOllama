//! Diff presentation projection, independent of physical rows.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub(super) fn rebuild_diff_view(&mut self) {
        self.diff_view = None;
        if self.display.panel == Panel::Changes && !self.display.loading && self.display.error.is_none()
            && (self.diff_mode == DiffMode::SideBySide || self.diff_context_collapsed) {
            let mut view = self.display.clone();
            let Some(diff)=self.diff.as_ref() else {return;};
            view.rows=std::sync::Arc::new(diff.review_page(self.display.start,
                self.diff_mode==DiffMode::SideBySide,self.diff_context_collapsed,self.locale()));
            self.diff_view = Some(view);
        }
    }
}
