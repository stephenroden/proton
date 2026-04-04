use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

pub struct OrderedQueue<T> {
    inner: Mutex<VecDeque<T>>,
    ready: Condvar,
}

impl<T> OrderedQueue<T> {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
        }
    }

    pub fn push(&self, value: T) {
        let mut queue = self
            .inner
            .lock()
            .expect("ordered queue mutex should not be poisoned");
        queue.push_back(value);
        self.ready.notify_one();
    }

    pub fn wait_pop(&self) -> T {
        let mut queue = self
            .inner
            .lock()
            .expect("ordered queue mutex should not be poisoned");
        loop {
            if let Some(value) = queue.pop_front() {
                return value;
            }
            queue = self
                .ready
                .wait(queue)
                .expect("ordered queue condvar wait should succeed");
        }
    }

    pub fn clear(&self) {
        if let Ok(mut queue) = self.inner.lock() {
            queue.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OrderedQueue;

    #[test]
    fn ordered_queue_preserves_publish_order() {
        let queue = OrderedQueue::new();
        queue.push(1u32);
        queue.push(2u32);

        assert_eq!(queue.wait_pop(), 1);
        assert_eq!(queue.wait_pop(), 2);
    }
}
