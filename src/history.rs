//! The places that the user went through. Independent of GPUI.

/// What to return to with back and forward. Each call takes the place that is left.
pub struct History<T> {
    before: Vec<T>,
    after: Vec<T>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            before: Vec::new(),
            after: Vec::new(),
        }
    }
}

impl<T> History<T> {
    /// Goes to a new place.
    pub fn visit(&mut self, left: T) {
        self.before.push(left);
        self.after.clear();
    }

    pub fn back(&mut self, left: T) -> Option<T> {
        let place = self.before.pop()?;
        self.after.push(left);
        Some(place)
    }

    pub fn forward(&mut self, left: T) -> Option<T> {
        let place = self.after.pop()?;
        self.before.push(left);
        Some(place)
    }

    /// All of them, in no order.
    pub fn places(&mut self) -> impl Iterator<Item = &mut T> {
        self.before.iter_mut().chain(&mut self.after)
    }

    pub fn can_go_back(&self) -> bool {
        !self.before.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.after.is_empty()
    }
}
