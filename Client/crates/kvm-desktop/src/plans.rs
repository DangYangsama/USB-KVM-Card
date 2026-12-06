//! Timed plan worker: steady pacing off the UI thread, reports into the single HID writer.

use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kvm_core::{PlanPlayer, SendPlan};
use kvm_ui::{PlatformEvent, TaskOutcome};

use crate::bus::EventBus;
use crate::hid::{HidCommand, HidSender};

pub(crate) enum PlanCommand {
    Run(Box<SendPlan>),
    Cancel,
    Shutdown,
}

pub struct PlanService {
    /// Dropped by `shutdown()` so a full queue cannot keep the worker alive.
    sender: Option<SyncSender<PlanCommand>>,
    handle: Option<JoinHandle<()>>,
}

impl PlanService {
    pub fn spawn(bus: EventBus, hid: HidSender) -> Self {
        let (sender, receiver) = sync_channel::<PlanCommand>(8);
        let handle = std::thread::Builder::new()
            .name("kvm-plans".to_string())
            .spawn(move || worker(receiver, bus, hid))
            .expect("spawn plan worker");
        Self {
            sender: Some(sender),
            handle: Some(handle),
        }
    }

    pub fn try_send(&self, command: PlanCommand) -> Result<(), TrySendError<PlanCommand>> {
        match &self.sender {
            Some(sender) => sender.try_send(command),
            None => Err(TrySendError::Disconnected(command)),
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(PlanCommand::Shutdown);
        }
        // Closing the channel unblocks a worker whose full queue missed `Shutdown`.
        self.sender = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PlanService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker(receiver: Receiver<PlanCommand>, bus: EventBus, hid: HidSender) {
    let mut player: Option<PlanPlayer> = None;
    // Plan start anchor; the player itself only tracks relative time.
    let mut started_at = Instant::now();
    loop {
        let Some(mut active) = player.take() else {
            match receiver.recv() {
                Ok(PlanCommand::Run(plan)) => {
                    let mut created = PlanPlayer::new(*plan);
                    // The thread owns the clock; `kvm-core` stays free of `Instant`.
                    started_at = Instant::now();
                    created.start();
                    bus.push(PlatformEvent::TaskProgress {
                        sent: 0,
                        total: created.plan().total_steps(),
                    });
                    player = Some(created);
                }
                Ok(PlanCommand::Cancel) => {
                    // Nothing running, nothing to release.
                }
                Ok(PlanCommand::Shutdown) | Err(_) => break,
            }
            continue;
        };

        let elapsed = started_at.elapsed();
        let wait = active
            .deadline()
            .map(|deadline| deadline.saturating_sub(elapsed))
            .unwrap_or(Duration::from_millis(2))
            .max(Duration::from_millis(1));
        match receiver.recv_timeout(wait) {
            Ok(PlanCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                let _ = release(&active, &hid);
                break;
            }
            Ok(PlanCommand::Cancel) => {
                let release = active.cancel();
                if let Some(payload) = release {
                    let _ = hid.try_send(HidCommand::Send(payload));
                }
                let (sent, total) = active.progress();
                bus.push(PlatformEvent::TaskFinished(TaskOutcome::Cancelled {
                    sent,
                    total,
                }));
                continue;
            }
            Ok(PlanCommand::Run(_)) => {
                log::warn!("ignoring a plan started while another one was running");
            }
            Err(RecvTimeoutError::Timeout) => {}
        }

        let (before, _) = active.progress();
        let ready = active.poll(started_at.elapsed());
        let mut queue_full = false;
        for payload in ready {
            if hid.try_send(HidCommand::Send(payload)).is_err() {
                queue_full = true;
                break;
            }
        }
        let (sent, total) = active.progress();
        if queue_full {
            let release = active.cancel();
            if let Some(payload) = release {
                let _ = hid.try_send(HidCommand::Send(payload));
            }
            bus.push(PlatformEvent::TaskFinished(TaskOutcome::Failed {
                sent,
                total,
                message: "the HID write queue is full".to_string(),
            }));
            continue;
        }
        if sent != before {
            bus.push(PlatformEvent::TaskProgress { sent, total });
        }
        if active.is_finished() {
            bus.push(PlatformEvent::TaskFinished(TaskOutcome::Completed {
                sent,
                total,
            }));
            continue;
        }
        player = Some(active);
    }
}

/// Flush the key-release payload a cancelled plan may still hold.
fn release(player: &PlanPlayer, hid: &HidSender) -> Result<(), TrySendError<HidCommand>> {
    let mut clone = player.clone();
    if let Some(payload) = clone.cancel() {
        hid.try_send(HidCommand::Send(payload))?;
    }
    Ok(())
}
