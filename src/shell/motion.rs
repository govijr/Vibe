//! Short, interruptible transitions between pane layouts.

use std::time::{Duration, Instant};

use super::{Divider, Rect};

const DURATION: Duration = Duration::from_millis(280);

#[derive(Default)]
pub(crate) struct LayoutMotion {
    area: Option<Rect>,
    ids: Vec<u64>,
    last: Vec<(u64, Rect)>,
    last_dividers: Vec<Divider>,
    from: Vec<(u64, Rect)>,
    from_dividers: Vec<Divider>,
    started: Option<Instant>,
    rearranged: bool,
}

fn between(a: Rect, b: Rect, t: f32) -> Rect {
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Rect { x: lerp(a.x, b.x), y: lerp(a.y, b.y), w: lerp(a.w, b.w).max(0.), h: lerp(a.h, b.h).max(0.) }
}

impl LayoutMotion {
    pub(crate) fn animate_rearrangement(&mut self) { self.rearranged = true; }

    /// Returns true while another frame is needed. Divider drags and window
    /// resizes update immediately; only changes to pane membership animate.
    pub(crate) fn update(&mut self, area: Rect, panes: &mut Vec<(u64, Rect)>, dividers: &mut Vec<Divider>, immediate: bool, now: Instant) -> bool {
        let mut ids: Vec<_> = panes.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        let changed = ids != self.ids;
        let same_area = self.area == Some(area);
        let shares_pane = ids.iter().any(|id| self.ids.binary_search(id).is_ok());
        if immediate || !same_area || (changed && !shares_pane) {
            self.started = None;
        } else if changed || self.rearranged {
            self.from = self.last.clone();
            self.from_dividers = self.last_dividers.clone();
            self.started = Some(now);
        }
        self.ids = ids;
        self.area = Some(area);
        self.rearranged = false;

        let mut animating = false;
        if let Some(start) = self.started {
            let elapsed = now.saturating_duration_since(start);
            if elapsed >= DURATION {
                self.started = None;
            } else {
                animating = true;
                // The app's existing ease has a gentle overshoot. Keep it
                // small so adjoining panes do not visibly cross one another.
                let t = crate::theme::swing(elapsed.as_secs_f32() / DURATION.as_secs_f32()).clamp(0., 1.015);
                for (id, target) in panes.iter_mut() {
                    let from = self.from.iter().find(|(old, _)| old == id).map(|(_, r)| *r)
                        .unwrap_or(Rect { x: target.x + target.w / 2., y: target.y + target.h / 2., w: 0., h: 0. });
                    *target = between(from, *target, t);
                }
                for divider in dividers.iter_mut() {
                    if let Some(old) = self.from_dividers.iter().find(|old| old.path == divider.path && old.axis == divider.axis) {
                        divider.area = between(old.area, divider.area, t);
                        divider.line = between(old.line, divider.line, t);
                    }
                }
            }
        }
        self.last = panes.clone();
        self.last_dividers = dividers.clone();
        animating
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn membership_changes_animate_and_dragging_stops_the_transition() {
        let now = Instant::now();
        let area = Rect { x: 0., y: 0., w: 1000., h: 600. };
        let mut motion = LayoutMotion::default();
        let mut initial = vec![(0, area)];
        assert!(!motion.update(area, &mut initial, &mut vec![], false, now));
        let target = vec![
            (0, Rect { w: 500., ..area }),
            (1, Rect { x: 501., w: 499., ..area }),
        ];
        let mut start = target.clone();
        assert!(motion.update(area, &mut start, &mut vec![], false, now));
        assert_eq!(start[0].1, area);
        assert_eq!(start[1].1.w, 0.);
        let mut middle = target.clone();
        assert!(motion.update(area, &mut middle, &mut vec![], false, now + Duration::from_millis(90)));
        assert!(middle[0].1.w > 500. && middle[0].1.w < 1000.);
        let mut dragged = target.clone();
        assert!(!motion.update(area, &mut dragged, &mut vec![], true, now + Duration::from_millis(100)));
        assert_eq!(dragged, target);
    }

    #[test]
    fn switching_unrelated_tabs_and_window_resizing_does_not_animate() {
        let now = Instant::now();
        let area = Rect { x: 0., y: 0., w: 800., h: 600. };
        let mut motion = LayoutMotion::default();
        motion.update(area, &mut vec![(1, area)], &mut vec![], false, now);
        assert!(!motion.update(area, &mut vec![(2, area)], &mut vec![], false, now));
        let larger = Rect { w: 900., ..area };
        assert!(!motion.update(larger, &mut vec![(2, larger), (3, larger)], &mut vec![], false, now));
    }

    #[test]
    fn rearrangement_animates_even_when_pane_membership_is_unchanged() {
        let now = Instant::now();
        let area = Rect { x: 0., y: 0., w: 800., h: 600. };
        let left = Rect { w: 400., ..area };
        let right = Rect { x: 400., ..left };
        let mut motion = LayoutMotion::default();
        motion.update(area, &mut vec![(0, left), (1, right)], &mut vec![], false, now);
        motion.animate_rearrangement();
        let mut target = vec![(0, right), (1, left)];
        assert!(motion.update(area, &mut target, &mut vec![], false, now));
        assert_eq!(target[0].1, left);
    }
}
