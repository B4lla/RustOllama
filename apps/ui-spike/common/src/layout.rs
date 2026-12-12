//! Shared responsive workbench policy in logical pixels; no toolkit handles.
use crate::{SplitAxis, Text};
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

pub const MAX_WINDOWS: usize = 4;
const NAV_MIN: u16 = 128;
const NAV_MAX: u16 = 288;
const CONTEXT_MIN: u16 = 160;
const CONTEXT_MAX: u16 = 360;
const SIDE_STEP: u16 = 24;
const SHARE_MIN: u8 = 25;
const SHARE_MAX: u8 = 75;
const CONTENT_MIN: u16 = 480;
const SPLIT_MIN: u16 = 640;
const WINDOW_MIN_WIDTH: u16 = 480;
const WINDOW_MIN_HEIGHT: u16 = 320;
const WINDOW_MAX_WIDTH: u16 = 3840;
const WINDOW_MAX_HEIGHT: u16 = 2160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize { pub width: u16, pub height: u16 }
impl WindowSize {
    pub fn new(width: u16, height: u16) -> Option<Self> {
        ((WINDOW_MIN_WIDTH..=WINDOW_MAX_WIDTH).contains(&width)
            && (WINDOW_MIN_HEIGHT..=WINDOW_MAX_HEIGHT).contains(&height))
            .then_some(Self { width, height })
    }
    pub(crate) fn observed(width: f64, height: f64) -> Option<(u16, Self)> {
        if !width.is_finite() || !height.is_finite() || width < 1. || height < 1. { return None; }
        let actual = width.round().clamp(1., f64::from(u16::MAX)) as u16;
        let size = Self {
            width: actual.clamp(WINDOW_MIN_WIDTH, WINDOW_MAX_WIDTH),
            height: height.round().clamp(f64::from(WINDOW_MIN_HEIGHT), f64::from(WINDOW_MAX_HEIGHT)) as u16,
        };
        Some((actual, size))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutPrefs {
    pub nav_width: u16,
    pub context_width: u16,
    pub primary_share: u8,
    pub context_visible: bool,
    pub top_navigation: bool,
}
impl Default for LayoutPrefs {
    fn default() -> Self {
        Self { nav_width: 150, context_width: 205, primary_share: 50,
            context_visible: true, top_navigation: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutCommand {
    ToggleTools, ToggleNavigation, ToggleContext, NavNarrower, NavWider,
    ContextNarrower, ContextWider, PrimarySmaller, PrimaryLarger, Reset,
}
/// Stable control IDs, localized text and actions shared by both adapters.
pub const LAYOUT_CONTROLS: [(&str, Text, LayoutCommand); 9] = [
    ("layout-navigation", Text::ToggleNavigation, LayoutCommand::ToggleNavigation),
    ("layout-context", Text::ToggleContext, LayoutCommand::ToggleContext),
    ("layout-nav-less", Text::NavNarrower, LayoutCommand::NavNarrower),
    ("layout-nav-more", Text::NavWider, LayoutCommand::NavWider),
    ("layout-context-less", Text::ContextNarrower, LayoutCommand::ContextNarrower),
    ("layout-context-more", Text::ContextWider, LayoutCommand::ContextWider),
    ("layout-primary-less", Text::PrimarySmaller, LayoutCommand::PrimarySmaller),
    ("layout-primary-more", Text::PrimaryLarger, LayoutCommand::PrimaryLarger),
    ("layout-reset", Text::ResetLayout, LayoutCommand::Reset),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutPlan {
    pub top_navigation: bool,
    pub nav_width: u16,
    /// Zero means hidden, whether by preference or available space.
    pub context_width: u16,
    pub split_axis: Option<SplitAxis>,
    pub primary_share: u8,
}
impl LayoutPrefs {
    pub fn new(nav_width: u16, context_width: u16, primary_share: u8,
        context_visible: bool, top_navigation: bool) -> Option<Self> {
        ((NAV_MIN..=NAV_MAX).contains(&nav_width)
            && (CONTEXT_MIN..=CONTEXT_MAX).contains(&context_width)
            && (SHARE_MIN..=SHARE_MAX).contains(&primary_share))
            .then_some(Self { nav_width, context_width, primary_share, context_visible, top_navigation })
    }
    pub fn adjusted(self, command: LayoutCommand) -> Self {
        let mut next = self;
        match command {
            LayoutCommand::ToggleTools => {}
            LayoutCommand::ToggleNavigation => next.top_navigation = !self.top_navigation,
            LayoutCommand::ToggleContext => next.context_visible = !self.context_visible,
            LayoutCommand::NavNarrower => next.nav_width = self.nav_width.saturating_sub(SIDE_STEP).max(NAV_MIN),
            LayoutCommand::NavWider => next.nav_width = self.nav_width.saturating_add(SIDE_STEP).min(NAV_MAX),
            LayoutCommand::ContextNarrower => next.context_width = self.context_width.saturating_sub(SIDE_STEP).max(CONTEXT_MIN),
            LayoutCommand::ContextWider => next.context_width = self.context_width.saturating_add(SIDE_STEP).min(CONTEXT_MAX),
            LayoutCommand::PrimarySmaller => next.primary_share = self.primary_share.saturating_sub(5).max(SHARE_MIN),
            LayoutCommand::PrimaryLarger => next.primary_share = self.primary_share.saturating_add(5).min(SHARE_MAX),
            LayoutCommand::Reset => return Self::default(),
        }
        next
    }
    pub fn plan(self, width: u16, split: Option<SplitAxis>) -> LayoutPlan {
        let top_navigation = self.top_navigation || width < self.nav_width.saturating_add(CONTENT_MIN);
        let nav_width = if top_navigation { 0 } else { self.nav_width };
        let available = width.saturating_sub(nav_width);
        let context_width = if self.context_visible && available >= self.context_width.saturating_add(CONTENT_MIN) {
            self.context_width
        } else { 0 };
        let center = available.saturating_sub(context_width);
        let split_axis = match split {
            Some(SplitAxis::SideBySide) if center < SPLIT_MIN => Some(SplitAxis::Stacked),
            other => other,
        };
        LayoutPlan { top_navigation, nav_width, context_width, split_axis,
            primary_share: if split_axis.is_some() { self.primary_share } else { 100 } }
    }
}

/// Process-local, RAII window budget. A fork shares only this counter, not a
/// buffer, read queue, session writer, or toolkit entity.
pub(crate) struct WindowLease { count: Arc<AtomicUsize> }
impl WindowLease {
    pub fn first() -> Self { Self { count: Arc::new(AtomicUsize::new(1)) } }
    pub fn count(&self) -> usize { self.count.load(Ordering::Relaxed) }
    pub fn acquire(&self) -> Option<Self> {
        self.count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n|
            (n < MAX_WINDOWS).then_some(n+1)).ok()?;
        Some(Self { count: Arc::clone(&self.count) })
    }
}
impl Drop for WindowLease {
    fn drop(&mut self) { self.count.fetch_sub(1, Ordering::AcqRel); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_layout_preserves_preferred_settings_and_navigation() {
        let prefs = LayoutPrefs::default();
        let wide = prefs.plan(1200, Some(SplitAxis::SideBySide));
        assert_eq!(wide.nav_width, 150);
        assert_eq!(wide.context_width, 205);
        assert_eq!(wide.split_axis, Some(SplitAxis::SideBySide));
        let narrow = prefs.plan(500, Some(SplitAxis::SideBySide));
        assert!(narrow.top_navigation);
        assert_eq!(narrow.nav_width, 0);
        assert_eq!(narrow.context_width, 0);
        assert_eq!(narrow.split_axis, Some(SplitAxis::Stacked));
        assert_eq!(prefs.plan(1200, Some(SplitAxis::SideBySide)), wide);
        assert_eq!(prefs.plan(1, None).primary_share, 100);
    }
    #[test]
    fn hidden_context_and_top_navigation_are_independent() {
        let prefs = LayoutPrefs::default().adjusted(LayoutCommand::ToggleNavigation);
        assert!(prefs.plan(1200, None).top_navigation);
        assert_eq!(prefs.plan(1200, None).context_width, 205);
        let hidden = prefs.adjusted(LayoutCommand::ToggleContext);
        assert_eq!(hidden.plan(1200, None).context_width, 0);
        assert!(hidden.plan(1200, None).top_navigation);
    }
    #[test]
    fn sizing_controls_saturate_and_reset() {
        let mut prefs = LayoutPrefs::default();
        for _ in 0..40 {
            prefs = prefs.adjusted(LayoutCommand::NavWider).adjusted(LayoutCommand::ContextNarrower)
                .adjusted(LayoutCommand::PrimaryLarger);
        }
        assert_eq!((prefs.nav_width, prefs.context_width, prefs.primary_share), (288,160,75));
        assert_eq!(prefs.adjusted(LayoutCommand::NavWider), prefs);
        for _ in 0..40 {
            prefs = prefs.adjusted(LayoutCommand::NavNarrower).adjusted(LayoutCommand::ContextWider)
                .adjusted(LayoutCommand::PrimarySmaller);
        }
        assert_eq!((prefs.nav_width, prefs.context_width, prefs.primary_share), (128,360,25));
        assert_eq!(prefs.adjusted(LayoutCommand::Reset), LayoutPrefs::default());
        assert!(LayoutPrefs::new(0,205,50,true,false).is_none());
        assert!(LayoutPrefs::new(150,205,100,true,false).is_none());
    }
    #[test]
    fn measured_window_size_ignores_invalid_and_clamps_restore_bounds() {
        assert!(WindowSize::observed(f64::NAN, 800.).is_none());
        assert!(WindowSize::observed(0., 0.).is_none());
        assert!(WindowSize::observed(1200., f64::INFINITY).is_none());
        assert_eq!(WindowSize::observed(300., 200.), Some((300, WindowSize { width: 480, height: 320 })));
        assert_eq!(WindowSize::observed(9000., 5000.), Some((9000, WindowSize { width: 3840, height: 2160 })));
        assert!(WindowSize::new(1200, 800).is_some());
        assert!(WindowSize::new(0, 800).is_none());
    }
    #[test]
    fn lease_budget_is_released_when_independent_window_drops() {
        let root = WindowLease::first();
        let mut children = (1..MAX_WINDOWS).filter_map(|_| root.acquire()).collect::<Vec<_>>();
        assert_eq!(root.count(), MAX_WINDOWS);
        assert!(root.acquire().is_none());
        drop(children.pop());
        assert_eq!(root.count(), MAX_WINDOWS-1);
        assert!(root.acquire().is_some());
        drop(children);
        assert_eq!(root.count(), 1);
    }
}
