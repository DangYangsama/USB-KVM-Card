//! Single-threaded event bus for `kvm-web`: queues `PlatformEvent`s and wakes `egui`.

use std::cell::RefCell;
use std::rc::Rc;

use kvm_ui::PlatformEvent;

#[derive(Default)]
struct Inner {
    events: Vec<PlatformEvent>,
    ctx: Option<egui::Context>,
}

/// Cheaply clonable handle shared by all Web platform modules on the browser main thread.
#[derive(Clone, Default)]
pub struct EventBus {
    inner: Rc<RefCell<Inner>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach the `egui::Context` once `WebRunner` creates it so pushes wake repaints immediately.
    pub fn attach(&self, ctx: egui::Context) {
        self.inner.borrow_mut().ctx = Some(ctx);
    }

    pub fn push(&self, event: PlatformEvent) {
        let ctx = {
            let mut inner = self.inner.borrow_mut();
            inner.events.push(event);
            inner.ctx.clone()
        };
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    pub fn wake(&self) {
        let ctx = self.inner.borrow().ctx.clone();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    pub fn drain(&self) -> Vec<PlatformEvent> {
        std::mem::take(&mut self.inner.borrow_mut().events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kvm_ui::Tone;

    #[test]
    fn bus_preserves_order_and_drains_cleanly() {
        let bus = EventBus::new();
        bus.push(PlatformEvent::FullscreenChanged(true));
        bus.push(PlatformEvent::Notice {
            tone: Tone::Success,
            text: "ok".to_string(),
        });
        let events = bus.drain();
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0], PlatformEvent::FullscreenChanged(true)));
        assert!(bus.drain().is_empty());
    }
}
