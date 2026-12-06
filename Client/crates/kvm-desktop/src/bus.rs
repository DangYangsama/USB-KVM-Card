//! Thread-safe event queue: workers push, the UI drains once per frame.

use std::sync::{Arc, Mutex};

use kvm_ui::PlatformEvent;

/// Upper bound so a stalled UI cannot grow the queue without limit.
const CAPACITY: usize = 4096;
/// Entries dropped when the cap is hit.
const TRIM: usize = 1024;

#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    queue: Mutex<Vec<PlatformEvent>>,
    ctx: Mutex<Option<egui::Context>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attach(&self, ctx: egui::Context) {
        *self
            .inner
            .ctx
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(ctx);
    }

    pub fn push(&self, event: PlatformEvent) {
        {
            let mut queue = self
                .inner
                .queue
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            queue.push(event);
            if queue.len() > CAPACITY {
                trim(&mut queue);
            }
        }
        self.wake();
    }

    pub fn wake(&self) {
        if let Some(ctx) = self
            .inner
            .ctx
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            ctx.request_repaint();
        }
    }

    pub fn drain(&self) -> Vec<PlatformEvent> {
        let mut queue = self
            .inner
            .queue
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut *queue)
    }
}

/// Keep connection-state events; drop all but the newest progress, which is stateless.
fn trim(queue: &mut Vec<PlatformEvent>) {
    if let Some(newest) = queue
        .iter()
        .rposition(|event| matches!(event, PlatformEvent::TaskProgress { .. }))
    {
        let mut index = 0;
        queue.retain(|event| {
            let position = index;
            index += 1;
            !matches!(event, PlatformEvent::TaskProgress { .. }) || position == newest
        });
    }
    if queue.len() > CAPACITY {
        queue.drain(..TRIM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_drops_progress_before_connection_state() {
        let bus = EventBus::new();
        bus.push(PlatformEvent::HidChanged(kvm_core::LinkState::Ready));
        for index in 0..(CAPACITY as u32 + 8) {
            bus.push(PlatformEvent::TaskProgress {
                sent: index,
                total: CAPACITY as u32,
            });
        }
        let queue = bus.drain();
        assert!(
            queue
                .iter()
                .any(|event| matches!(event, PlatformEvent::HidChanged(_))),
            "a connection state event was dropped"
        );
        assert!(
            queue.len() <= CAPACITY,
            "the queue grew past its limit: {}",
            queue.len()
        );
    }

    #[test]
    fn the_newest_progress_event_is_the_one_kept() {
        let bus = EventBus::new();
        for index in 0..(CAPACITY as u32 + 2) {
            bus.push(PlatformEvent::TaskProgress {
                sent: index,
                total: CAPACITY as u32,
            });
        }
        let queue = bus.drain();
        let newest = queue
            .iter()
            .filter_map(|event| match event {
                PlatformEvent::TaskProgress { sent, .. } => Some(*sent),
                _ => None,
            })
            .max();
        assert_eq!(
            newest,
            Some(CAPACITY as u32 + 1),
            "the newest progress value was lost"
        );
    }
}
