use std::ops::Range;

/// Hands out ranges of a buffer and takes them back.
#[derive(Default)]
pub struct RangePool {
    /// In rising order, never empty and never touching.
    free: Vec<Range<u32>>,
    /// Everything from here on was never given out, or came back.
    end: u32,
}

impl RangePool {
    /// Everything given out lies below this.
    pub fn end(&self) -> u32 {
        self.end
    }

    /// The first place that fits below `limit`.
    pub fn take(&mut self, count: u32, limit: u32) -> Option<Range<u32>> {
        if let Some(at) = self.free.iter().position(|free| free.end - free.start >= count) {
            let free = &mut self.free[at];
            let taken = free.start..free.start + count;
            free.start = taken.end;
            if free.start == free.end {
                self.free.remove(at);
            }
            return Some(taken);
        }
        let taken = self.end..self.end.checked_add(count).filter(|end| *end <= limit)?;
        self.end = taken.end;
        Some(taken)
    }

    pub fn give_back(&mut self, range: Range<u32>) {
        if range.is_empty() {
            return;
        }
        let at = self.free.partition_point(|free| free.start < range.start);
        self.free.insert(at, range);
        if at + 1 < self.free.len() && self.free[at].end == self.free[at + 1].start {
            self.free[at].end = self.free.remove(at + 1).end;
        }
        if at > 0 && self.free[at - 1].end == self.free[at].start {
            self.free[at - 1].end = self.free.remove(at).end;
        }
        if self.free.last().is_some_and(|last| last.end == self.end) {
            self.end = self.free.pop().map_or(self.end, |last| last.start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_come_back_in_any_order() {
        let mut pool = RangePool::default();
        let [a, b, c] = [3, 4, 5].map(|count| pool.take(count, 12).unwrap());
        assert_eq!((a.clone(), b.clone(), c.clone()), (0..3, 3..7, 7..12));
        assert_eq!(pool.take(1, 12), None);
        pool.give_back(a);
        assert_eq!(pool.take(4, 12), None, "three are free");
        pool.give_back(b);
        assert_eq!(pool.take(6, 12), Some(0..6), "the two became one");
        pool.give_back(c);
        assert_eq!(pool.end(), 6);
        pool.give_back(0..6);
        assert_eq!((pool.end(), pool.take(12, 12)), (0, Some(0..12)));
    }
}
