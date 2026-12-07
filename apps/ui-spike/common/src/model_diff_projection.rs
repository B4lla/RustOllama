//! Diff presentation projection, independent of physical rows.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub(super) fn rebuild_diff_view(&mut self) {
        self.diff_view = None;
        if self.display.panel == Panel::Changes && !self.display.loading && self.display.error.is_none()
            && (self.diff_mode == DiffMode::SideBySide || self.diff_context_collapsed) {
            let mut view = self.display.clone();
            let rows = if self.diff_context_collapsed {
                diff_review::fold_context(&self.display.rows, self.locale())
            } else {
                self.display.rows.as_ref().clone()
            };
            view.rows = std::sync::Arc::new(if self.diff_mode == DiffMode::SideBySide {
                diff_review::project(&rows)
            } else { rows });
            self.diff_view = Some(view);
        }
    }
}
