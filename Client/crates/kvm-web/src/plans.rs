//! Single-threaded async `PlanPlayer` runner for browser timers.

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use kvm_core::{PlanPlayer, SendPlan};
    use kvm_ui::{PlatformEvent, TaskOutcome};
    use wasm_bindgen_futures::spawn_local;
    use web_time::Instant;

    use crate::bus::EventBus;
    use crate::hid::{sleep_ms, WebHidService};

    struct PlanInner {
        running: bool,
        cancel_requested: bool,
        generation: u64,
    }

    #[derive(Clone)]
    pub struct WebPlanRunner {
        bus: EventBus,
        hid: WebHidService,
        inner: Rc<RefCell<PlanInner>>,
    }

    impl WebPlanRunner {
        pub fn new(bus: EventBus, hid: WebHidService) -> Self {
            Self {
                bus,
                hid,
                inner: Rc::new(RefCell::new(PlanInner {
                    running: false,
                    cancel_requested: false,
                    generation: 0,
                })),
            }
        }

        pub fn run(&self, plan: SendPlan) {
            let generation = {
                let mut inner = self.inner.borrow_mut();
                if inner.running {
                    self.bus
                        .push(PlatformEvent::TaskFinished(TaskOutcome::Failed {
                            sent: 0,
                            total: 0,
                            message: "an input task is already running".to_string(),
                        }));
                    return;
                }
                inner.running = true;
                inner.cancel_requested = false;
                inner.generation = inner.generation.wrapping_add(1);
                inner.generation
            };

            let this = self.clone();
            spawn_local(async move {
                this.drive_plan(plan, generation).await;
            });
        }

        pub fn cancel(&self) {
            let mut inner = self.inner.borrow_mut();
            if inner.running {
                inner.cancel_requested = true;
            }
        }

        pub fn shutdown(&self) {
            let mut inner = self.inner.borrow_mut();
            inner.cancel_requested = true;
            inner.generation = inner.generation.wrapping_add(1);
            inner.running = false;
        }

        async fn drive_plan(&self, plan: SendPlan, generation: u64) {
            let mut player = PlanPlayer::new(plan);
            let started_at = Instant::now();
            player.start();
            self.bus.push(PlatformEvent::TaskProgress {
                sent: 0,
                total: player.plan().total_steps(),
            });

            loop {
                let (cancelled, stale) = {
                    let inner = self.inner.borrow();
                    (inner.cancel_requested, inner.generation != generation)
                };
                if stale {
                    if let Some(release) = player.cancel() {
                        let _ = self.hid.send_payload(release);
                    }
                    return;
                }
                if cancelled {
                    if let Some(release) = player.cancel() {
                        let _ = self.hid.send_payload(release);
                    }
                    let (sent, total) = player.progress();
                    self.inner.borrow_mut().running = false;
                    self.bus
                        .push(PlatformEvent::TaskFinished(TaskOutcome::Cancelled {
                            sent,
                            total,
                        }));
                    return;
                }

                let (before, _) = player.progress();
                let ready = player.poll(started_at.elapsed());
                let mut queue_full = false;
                for payload in ready {
                    if self.hid.send_payload(payload).is_err() {
                        queue_full = true;
                        break;
                    }
                }
                let (sent, total) = player.progress();
                if queue_full {
                    if let Some(release) = player.cancel() {
                        let _ = self.hid.send_payload(release);
                    }
                    self.inner.borrow_mut().running = false;
                    self.bus
                        .push(PlatformEvent::TaskFinished(TaskOutcome::Failed {
                            sent,
                            total,
                            message: "the HID write queue is full".to_string(),
                        }));
                    return;
                }
                if sent != before {
                    self.bus.push(PlatformEvent::TaskProgress { sent, total });
                }
                if player.is_finished() {
                    self.inner.borrow_mut().running = false;
                    self.bus
                        .push(PlatformEvent::TaskFinished(TaskOutcome::Completed {
                            sent,
                            total,
                        }));
                    return;
                }

                let elapsed = started_at.elapsed();
                let wait = player
                    .deadline()
                    .map(|deadline| deadline.saturating_sub(elapsed))
                    .unwrap_or(Duration::from_millis(4))
                    .max(Duration::from_millis(1));
                // Cap individual sleep chunks to 50ms so Cancel remains crisp during long pauses.
                let chunk_ms = wait.min(Duration::from_millis(50)).as_millis() as i32;
                sleep_ms(chunk_ms).await;
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::WebPlanRunner;
