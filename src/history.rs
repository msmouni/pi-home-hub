use crate::protocol::Reading;
use std::collections::VecDeque;

/// Latest readings of a sensor, oldest first, limited in age and number.
pub struct History {
    readings: VecDeque<Reading>,
    max_age_ms: i64,
    max_points: usize,
}

impl History {
    pub fn new(max_age_ms: i64, max_points: usize) -> Self {
        Self {
            readings: VecDeque::new(),
            max_age_ms,
            max_points,
        }
    }

    pub fn push(&mut self, reading: Reading) {
        // The Pi has no clock: the time jumps forward once synchronized, dropping the wrong
        // timestamps. If it goes backward, readings "from the future" are dropped too.
        let now = reading.ts;
        self.readings
            .retain(|r| r.ts <= now && now - r.ts <= self.max_age_ms);

        while self.readings.len() >= self.max_points {
            self.readings.pop_front();
        }
        self.readings.push_back(reading);
    }

    /// Readings since a time. When there are more than `max_points`, only the last one of each
    /// group is returned: always real readings, including the latest.
    pub fn get(&self, since: i64, max_points: usize) -> Vec<Reading> {
        let mut selected = Vec::new();
        for reading in &self.readings {
            if reading.ts >= since {
                selected.push(reading.clone());
            }
        }

        let group = selected.len().div_ceil(max_points.max(1)).max(1);

        // Grouped from the end, to always keep the latest reading
        let mut kept: Vec<Reading> = selected.into_iter().rev().step_by(group).collect();
        kept.reverse();
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Values;

    fn reading(ts: i64, value: f64) -> Reading {
        Reading {
            ts,
            values: Values::from([("t".to_string(), value)]),
        }
    }

    fn times(history: &History) -> Vec<i64> {
        history.get(0, 100).iter().map(|r| r.ts).collect()
    }

    #[test]
    fn is_limited() {
        let mut history = History::new(100, 3);

        for ts in [10, 20, 30, 40] {
            history.push(reading(ts, 0.0));
        }
        assert_eq!(times(&history), [20, 30, 40]);

        history.push(reading(130, 0.0));
        assert_eq!(times(&history), [30, 40, 130]);

        // Clock changes
        history.push(reading(10_000, 0.0));
        assert_eq!(times(&history), [10_000]);
        history.push(reading(500, 0.0));
        assert_eq!(times(&history), [500]);
    }

    #[test]
    fn returns_real_readings() {
        let mut history = History::new(1000, 100);
        for i in 0..5 {
            history.push(reading(i * 10, i as f64));
        }

        assert_eq!(history.get(0, 5).len(), 5);
        assert_eq!(
            history.get(0, 3),
            [reading(0, 0.0), reading(20, 2.0), reading(40, 4.0)]
        );
        assert_eq!(history.get(0, 2), [reading(10, 1.0), reading(40, 4.0)]);
        assert_eq!(history.get(0, 1), [reading(40, 4.0)]);

        assert_eq!(history.get(25, 100).len(), 2);
        assert!(history.get(1000, 100).is_empty());
    }
}
