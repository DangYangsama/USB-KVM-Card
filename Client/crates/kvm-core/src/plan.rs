//! Timed "wait, then send" report sequences; the player only uses caller-fed elapsed time.

use std::time::Duration;

use crate::protocol::{neutral_keyboard, Payload};

pub const CHORD_HOLD: Duration = Duration::from_millis(100);

pub const TEXT_KEY_HOLD: Duration = Duration::from_millis(10);

pub const TEXT_KEY_GAP: Duration = Duration::from_millis(10);

/// Slow pace for BIOS/UEFI and old systems that drop reports closer than ~30 ms.
pub const SLOW_TEXT_KEY_HOLD: Duration = Duration::from_millis(50);

pub const SLOW_TEXT_KEY_GAP: Duration = Duration::from_millis(60);

/// Upper bound so a pathological paste cannot allocate without limit.
pub const MAX_TEXT_CHARS: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedAction {
    /// Wait after the previous action before this one is sent.
    pub delay: Duration,
    pub payload: Payload,
    /// 1-based step this action completes, for progress reporting.
    pub step: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendPlan {
    actions: Vec<TimedAction>,
    description: String,
    total_steps: u32,
    kind: PlanKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlanKind {
    #[default]
    Chord,
    Text,
}

impl SendPlan {
    pub fn actions(&self) -> &[TimedAction] {
        &self.actions
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn total_steps(&self) -> u32 {
        self.total_steps
    }

    pub fn kind(&self) -> PlanKind {
        self.kind
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    pub fn duration(&self) -> Duration {
        self.actions.iter().map(|action| action.delay).sum()
    }

    pub fn press_release(description: impl Into<String>, payload: Payload) -> Self {
        Self {
            actions: vec![
                TimedAction {
                    delay: Duration::ZERO,
                    payload,
                    step: 1,
                },
                TimedAction {
                    delay: CHORD_HOLD,
                    payload: neutral_keyboard(),
                    step: 1,
                },
            ],
            description: description.into(),
            total_steps: 1,
            kind: PlanKind::Chord,
        }
    }

    /// `text` is normalised first; unsupported characters are rejected.
    pub fn typing(text: &str) -> Result<Self, TextPlanError> {
        Self::typing_paced(text, TEXT_KEY_HOLD, TEXT_KEY_GAP)
    }

    /// Some BIOS/UEFI setups only accept wider hold/gap pairs; see the `SLOW_*` presets.
    pub fn typing_paced(text: &str, hold: Duration, gap: Duration) -> Result<Self, TextPlanError> {
        let chars = crate::text::normalized_chars(text);
        if chars.len() > MAX_TEXT_CHARS {
            return Err(TextPlanError::TooLong(chars.len()));
        }
        let unsupported = crate::text::precheck(text);
        if !unsupported.is_empty() {
            return Err(TextPlanError::Unsupported(unsupported));
        }
        let mut actions = Vec::with_capacity(chars.len() * 2);
        for (index, ch) in chars.iter().copied().enumerate() {
            let key = crate::text::key_for_char(ch).expect("prechecked");
            let press_delay = if index == 0 { Duration::ZERO } else { gap };
            actions.push(TimedAction {
                delay: press_delay,
                payload: key.press_payload(),
                step: index as u32 + 1,
            });
            actions.push(TimedAction {
                delay: hold,
                payload: neutral_keyboard(),
                step: index as u32 + 1,
            });
        }
        Ok(Self {
            actions,
            description: format!("Typing {} character(s)", chars.len()),
            total_steps: chars.len() as u32,
            kind: PlanKind::Text,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TextPlanError {
    #[error("{} character(s) cannot be typed on a US keyboard", .0.len())]
    Unsupported(Vec<crate::text::UnsupportedChar>),
    #[error("text is too long ({0} characters, limit {MAX_TEXT_CHARS})")]
    TooLong(usize),
}

/// Time comes from the caller, so the state machine needs no platform clock.
#[derive(Debug, Clone)]
pub struct PlanPlayer {
    plan: SendPlan,
    next_index: usize,
    /// Elapsed time at which the next action is due, relative to the start.
    next_due: Option<Duration>,
    sent_steps: u32,
    started: bool,
    elapsed: Duration,
}

impl PlanPlayer {
    pub fn new(plan: SendPlan) -> Self {
        Self {
            plan,
            next_index: 0,
            next_due: None,
            sent_steps: 0,
            started: false,
            elapsed: Duration::ZERO,
        }
    }

    pub fn plan(&self) -> &SendPlan {
        &self.plan
    }

    pub fn progress(&self) -> (u32, u32) {
        (self.sent_steps, self.plan.total_steps)
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn is_finished(&self) -> bool {
        self.started && self.next_index >= self.plan.actions.len()
    }

    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// Arm the plan; the first action is due after its own delay.
    pub fn start(&mut self) {
        self.started = true;
        self.elapsed = Duration::ZERO;
        self.next_due = self.plan.actions.first().map(|action| action.delay);
    }

    pub fn deadline(&self) -> Option<Duration> {
        self.next_due
    }

    /// Reports due at `elapsed`; more than one only when the caller woke up late.
    pub fn poll(&mut self, elapsed: Duration) -> Vec<Payload> {
        self.elapsed = elapsed;
        let mut ready = Vec::new();
        while let (Some(due), true) = (self.next_due, self.started) {
            if elapsed < due {
                break;
            }
            let Some(action) = self.plan.actions.get(self.next_index).copied() else {
                self.next_due = None;
                break;
            };
            ready.push(action.payload);
            self.sent_steps = action.step;
            self.next_index += 1;
            self.next_due = self
                .plan
                .actions
                .get(self.next_index)
                .map(|next| elapsed + next.delay);
        }
        ready
    }

    /// Abandon the rest; returns a release report when a key may still be held.
    pub fn cancel(&mut self) -> Option<Payload> {
        if !self.started || self.next_index == 0 {
            self.next_index = self.plan.actions.len();
            self.next_due = None;
            return None;
        }
        self.next_index = self.plan.actions.len();
        self.next_due = None;
        Some(neutral_keyboard())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{keyboard_report, modifier};

    #[test]
    fn chord_plan_presses_then_releases() {
        let plan = SendPlan::press_release(
            "Ctrl+Alt+Del",
            keyboard_report(
                modifier::LEFT_CTRL | modifier::LEFT_ALT,
                [0x4C, 0, 0, 0, 0, 0],
            ),
        );
        assert_eq!(plan.actions().len(), 2);
        assert_eq!(plan.actions()[0].payload.byte(0), 1);
        assert_eq!(plan.actions()[1].payload, neutral_keyboard());
        assert_eq!(plan.total_steps(), 1);
    }

    #[test]
    fn typing_plan_pairs_every_press_with_a_release() {
        let plan = SendPlan::typing("ab").expect("plan");
        assert_eq!(plan.actions().len(), 4);
        assert_eq!(plan.total_steps(), 2);
        assert_eq!(plan.actions()[0].payload.byte(4), 0x04);
        assert_eq!(plan.actions()[1].payload, neutral_keyboard());
        assert_eq!(plan.actions()[2].payload.byte(4), 0x05);
        assert_eq!(plan.actions()[2].delay, TEXT_KEY_GAP);
        assert_eq!(plan.actions()[3].payload, neutral_keyboard());
    }

    #[test]
    fn typing_crlf_produces_a_single_enter() {
        let plan = SendPlan::typing("a\r\nb").expect("plan");
        let presses: Vec<u8> = plan
            .actions()
            .iter()
            .step_by(2)
            .map(|action| action.payload.byte(4))
            .collect();
        assert_eq!(presses, vec![0x04, 0x28, 0x05]);
    }

    #[test]
    fn unsupported_text_is_rejected_before_sending() {
        match SendPlan::typing("中文") {
            Err(TextPlanError::Unsupported(chars)) => assert_eq!(chars.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn slow_typing_uses_the_wide_pace() {
        let fast = SendPlan::typing("ab").expect("plan");
        let slow =
            SendPlan::typing_paced("ab", SLOW_TEXT_KEY_HOLD, SLOW_TEXT_KEY_GAP).expect("plan");
        assert_eq!(fast.actions().len(), slow.actions().len());
        assert_eq!(slow.actions()[1].delay, SLOW_TEXT_KEY_HOLD);
        assert_eq!(slow.actions()[2].delay, SLOW_TEXT_KEY_GAP);
        assert!(slow.duration() > fast.duration());
        assert_eq!(slow.total_steps(), 2);
    }

    #[test]
    fn player_emits_actions_at_their_deadlines() {
        let plan = SendPlan::typing("ab").expect("plan");
        let mut player = PlanPlayer::new(plan);
        player.start();

        assert_eq!(player.deadline(), Some(Duration::ZERO));
        assert!(player.poll(Duration::ZERO).len() == 1);
        assert!(player.poll(Duration::ZERO).is_empty());
        assert_eq!(player.progress(), (1, 2));

        let later = TEXT_KEY_HOLD;
        assert_eq!(player.poll(later).len(), 1);
        let later = later + TEXT_KEY_GAP;
        assert_eq!(player.poll(later).len(), 1);
        let later = later + TEXT_KEY_HOLD;
        assert_eq!(player.poll(later).len(), 1);
        assert!(player.is_finished());
        assert_eq!(player.progress(), (2, 2));
    }

    #[test]
    fn player_never_bursts_when_it_wakes_up_late() {
        let plan = SendPlan::typing("abc").expect("plan");
        let mut player = PlanPlayer::new(plan);
        player.start();
        assert_eq!(player.poll(Duration::from_secs(1)).len(), 1);
        assert!(!player.is_finished());
        assert_eq!(player.elapsed(), Duration::from_secs(1));
    }

    #[test]
    fn cancel_returns_a_release_report_only_after_a_press() {
        let plan = SendPlan::typing("ab").expect("plan");
        let mut player = PlanPlayer::new(plan);
        player.start();
        assert_eq!(player.cancel(), None);

        let plan = SendPlan::typing("ab").expect("plan");
        let mut player = PlanPlayer::new(plan);
        player.start();
        player.poll(Duration::ZERO);
        assert_eq!(player.cancel(), Some(neutral_keyboard()));
        assert!(player.poll(Duration::from_secs(1)).is_empty());
    }
}
