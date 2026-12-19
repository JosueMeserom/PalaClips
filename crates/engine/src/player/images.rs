use std::collections::VecDeque;

pub const AHEAD: usize = 4;
const ROUNDING_SECS: f64 = 0.000_5;

#[derive(Debug)]
pub struct Images<T> {
    queue: VecDeque<(f64, T)>,
    shown: bool,
    ended: bool,
}

impl<T> Default for Images<T> {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            shown: false,
            ended: false,
        }
    }
}

impl<T> Images<T> {
    pub fn push(&mut self, at: f64, image: T) {
        self.queue.push_back((at, image));
    }

    pub fn end(&mut self) {
        self.ended = true;
    }

    pub fn wants_more(&self) -> bool {
        !self.ended && self.queue.len() < AHEAD
    }

    pub fn advance(&mut self, now: f64) -> u64 {
        let mut skipped = 0;
        while self
            .queue
            .get(1)
            .is_some_and(|(at, _)| *at <= now + ROUNDING_SECS)
        {
            self.queue.pop_front();
            skipped += u64::from(!std::mem::take(&mut self.shown));
        }
        skipped
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn settled(&self) -> bool {
        self.ended || self.queue.len() > 1
    }

    pub fn unseen(&self) -> Option<&(f64, T)> {
        self.queue.front().filter(|_| !self.shown)
    }

    pub fn mark_shown(&mut self) {
        self.shown = true;
    }

    pub fn show_again(&mut self) {
        self.shown = false;
    }

    pub fn next_at(&self) -> Option<f64> {
        self.queue.get(1).map(|(at, _)| *at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thirds(count: usize) -> Images<usize> {
        let mut images = Images::default();
        for index in 0..count {
            images.push(index as f64 / 3.0, index);
        }
        images
    }

    fn shown_at(images: &mut Images<usize>, now: f64) -> Option<usize> {
        images.advance(now);
        let image = images.unseen().map(|(_, image)| *image);
        images.mark_shown();
        image
    }

    #[test]
    fn each_image_is_shown_once_and_late_ones_are_skipped() {
        let mut images = thirds(4);
        assert_eq!(shown_at(&mut images, 0.0), Some(0));
        assert_eq!(shown_at(&mut images, 0.2), None);
        assert_eq!(shown_at(&mut images, 0.333_2), Some(1));
        assert_eq!(shown_at(&mut images, 1.1), Some(3));
        assert_eq!(images.next_at(), None);
    }

    #[test]
    fn the_image_of_a_position_is_known_once_the_next_one_or_the_end_is_reached() {
        let mut images = thirds(1);
        images.advance(5.0);
        assert!(!images.settled());
        images.push(1.0 / 3.0, 1);
        images.advance(0.1);
        assert!(images.settled());
        assert_eq!(images.unseen().map(|(_, image)| *image), Some(0));
        images.advance(5.0);
        assert!(!images.settled());
        images.end();
        assert!(images.settled());
        assert_eq!(images.unseen().map(|(_, image)| *image), Some(1));
    }

    #[test]
    fn a_few_images_are_kept_ahead() {
        assert!(thirds(AHEAD - 1).wants_more());
        assert!(!thirds(AHEAD).wants_more());
        let mut last = thirds(1);
        last.end();
        assert!(!last.wants_more());
    }

    #[test]
    fn the_current_image_can_be_drawn_again() {
        let mut images = thirds(2);
        assert_eq!(shown_at(&mut images, 0.0), Some(0));
        images.show_again();
        assert_eq!(shown_at(&mut images, 0.0), Some(0));
    }
}
