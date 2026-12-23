//! Управляемая имитация рабочего стола без сна и доступа к приложениям.
use super::*;
use std::cell::Cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    WaitingForFocus,
    BeforeWrite,
    WaitingForInput,
    ModifierDown,
    WaitingForRestore,
}

struct Fake<'a> {
    gate: DeliveryGate,
    focus: Cell<bool>,
    kind: FieldKind,
    expected_write: &'static str,
    revision: Cell<u32>,
    clipboard: Cell<&'static str>,
    keys: Cell<usize>,
    commits: Cell<usize>,
    input_error: Cell<bool>,
    restore_error: Cell<bool>,
    step: &'a dyn Fn(Step, &Fake<'_>),
}

impl<'a> Fake<'a> {
    fn new(step: &'a dyn Fn(Step, &Fake<'_>)) -> Self {
        Self {
            gate: DeliveryGate::default(),
            focus: Cell::new(true),
            kind: FieldKind::Editor,
            expected_write: "dictation",
            revision: Cell::new(0),
            clipboard: Cell::new("original"),
            keys: Cell::new(0),
            commits: Cell::new(0),
            input_error: Cell::new(false),
            restore_error: Cell::new(false),
            step,
        }
    }

    fn copy(&self, value: &'static str) {
        self.clipboard.set(value);
        self.revision.set(self.revision.get() + 1);
    }

    fn run(&self) -> PasteStatus {
        self.run_with("dictation")
    }

    fn run_with(&self, text: &str) -> PasteStatus {
        deliver(text, self, &self.gate, || {
            assert!(!self.gate.can_cancel());
            self.commits.set(self.commits.get() + 1);
        })
    }
}

impl Desktop for Fake<'_> {
    type Lease = (u32, &'static str);

    fn focused(&self) -> FocusCheck<FieldKind> {
        self.focus
            .get()
            .then_some(self.kind)
            .ok_or(FallbackReason::FocusChanged)
    }

    fn write(
        &self,
        text: &str,
        can_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self::Lease> {
        (self.step)(Step::BeforeWrite, self);
        if let Err(reason) = can_write() {
            return Ok(Err(reason));
        }
        let previous = self.clipboard.get();
        assert_eq!(text, self.expected_write);
        self.copy(self.expected_write);
        Ok(Ok((self.revision.get(), previous)))
    }

    fn had_contents(&self, lease: &Self::Lease) -> bool {
        !lease.1.is_empty()
    }

    fn owns(&self, lease: &Self::Lease) -> bool {
        lease.0 == self.revision.get()
    }

    fn restore(&self, lease: &mut Self::Lease) -> Result<bool> {
        if !self.owns(lease) {
            return Ok(false);
        }
        if self.restore_error.get() {
            return Err(PasteError::ClipboardWrite("fake".into()));
        }
        self.copy(lease.1);
        Ok(true)
    }

    fn send(
        &self,
        begin: impl FnOnce() -> bool,
        still_safe: impl FnOnce() -> bool,
    ) -> Result<bool> {
        if !begin() {
            return Ok(false);
        }
        self.keys.set(1);
        (self.step)(Step::ModifierDown, self);
        if self.input_error.get() {
            return Err(PasteError::InputSimulation("fake".into()));
        }
        if !still_safe() {
            return Ok(false);
        }
        self.keys.set(2);
        Ok(true)
    }

    fn wait(&self, duration: Duration) {
        let step = match duration.as_millis() as u64 {
            FOCUS_POLL_MS => Step::WaitingForFocus,
            PRE_PASTE_DELAY_MS => Step::WaitingForInput,
            RESTORE_DELAY_MS => Step::WaitingForRestore,
            _ => panic!("unexpected delay"),
        };
        (self.step)(step, self);
    }
}

#[test]
fn only_terminal_paste_joins_paragraphs_and_preserves_inline_spacing() {
    let text = "\r\n  Раз,  два!  \r\n \n  Три?\rЧетыре.\u{85}Пять\u{2028}шесть\u{2029}семь… \n";
    for (kind, expected) in [
        (FieldKind::Editor, text),
        (
            FieldKind::Terminal,
            "Раз,  два! Три? Четыре. Пять шесть семь…",
        ),
    ] {
        let mut desk = Fake::new(&|_, _| {});
        desk.kind = kind;
        desk.expected_write = expected;
        assert_eq!(desk.run_with(text), PasteStatus::Pasted);
        assert_eq!((desk.commits.get(), desk.keys.get()), (1, 2));
        assert_eq!(desk.clipboard.get(), "original");
    }
}

#[test]
fn failed_terminal_input_never_leaves_a_flattened_copy_for_manual_paste() {
    let mut desk = Fake::new(&|_, _| {});
    desk.kind = FieldKind::Terminal;
    desk.expected_write = "One. Two.";
    desk.clipboard.set("");
    desk.input_error.set(true);
    assert_eq!(
        desk.run_with("One.\n\nTwo."),
        PasteStatus::ResultWindow(FallbackReason::InputFailed)
    );
    assert_eq!(desk.clipboard.get(), "");
}

#[test]
fn terminal_review_rejects_controls_before_trimming_or_writing() {
    for text in [
        "a\tb",
        "first\r\n\tsecond",
        "line\u{b}\n",
        "line\n\u{c}",
        "a\0b",
        "a\u{1b}b",
        "a\u{7f}b",
        "a\u{9b}b",
    ] {
        let mut desk = Fake::new(&|_, _| panic!("unexpected desktop operation"));
        desk.kind = FieldKind::Terminal;
        assert_eq!(
            deliver(text, &desk, &desk.gate, || panic!("unexpected input")),
            PasteStatus::ResultWindow(FallbackReason::TerminalReview)
        );
        assert_eq!((desk.keys.get(), desk.revision.get()), (0, 0));
        assert_eq!(desk.clipboard.get(), "original");
        assert_eq!(FieldKind::Editor.prepare_text(text).unwrap(), text);
    }
}

#[test]
fn one_terminal_paste_restores_clipboard_and_respects_cancellation() {
    let mut desk = Fake::new(&|_, _| {});
    desk.kind = FieldKind::Terminal;
    assert_eq!(desk.run(), PasteStatus::Pasted);
    assert_eq!((desk.commits.get(), desk.keys.get()), (1, 2));
    assert_eq!(desk.clipboard.get(), "original");
    let paragraph = "  Длинная фраза. Ещё одно предложение. ".repeat(100);
    assert_eq!(
        FieldKind::Terminal.prepare_text(&paragraph).unwrap(),
        paragraph
    );

    let mut cancelled = Fake::new(&|_, _| panic!("unexpected desktop operation"));
    cancelled.kind = FieldKind::Terminal;
    cancelled.gate.cancel();
    assert_eq!(cancelled.run(), PasteStatus::Cancelled);
    assert_eq!(cancelled.revision.get(), 0);
}

#[test]
fn cancel_during_preparation_prevents_input_and_restores_only_our_copy() {
    for cancel_at in [Step::BeforeWrite, Step::WaitingForInput] {
        let hook = |step, desk: &Fake<'_>| {
            if step == cancel_at {
                desk.gate.cancel();
            }
        };
        let desk = Fake::new(&hook);
        assert_eq!(desk.run(), PasteStatus::Cancelled);
        assert_eq!(desk.commits.get(), 0);
        assert_eq!(desk.keys.get(), 0);
        assert_eq!(desk.clipboard.get(), "original");
        assert_eq!(
            desk.revision.get(),
            if cancel_at == Step::BeforeWrite { 0 } else { 2 }
        );
    }

    let desk = Fake::new(&|step, desk| {
        if step == Step::WaitingForInput {
            desk.copy("user");
            desk.gate.cancel();
        }
    });
    assert_eq!(desk.run(), PasteStatus::Cancelled);
    assert_eq!(desk.keys.get(), 0);
    assert_eq!(desk.clipboard.get(), "user");
}

#[test]
fn late_cancel_finishes_exactly_one_paste_and_restores_the_original() {
    let desk = Fake::new(&|step, desk| {
        if matches!(step, Step::ModifierDown | Step::WaitingForRestore) {
            desk.gate.cancel();
            assert!(!desk.gate.cancelled());
            assert_eq!(desk.clipboard.get(), "dictation");
        }
    });
    assert_eq!(desk.run(), PasteStatus::Pasted);
    assert_eq!(desk.commits.get(), 1);
    assert_eq!(desk.keys.get(), 2);
    assert_eq!(desk.clipboard.get(), "original");
}

#[test]
fn return_to_original_field_can_succeed_before_clipboard_preparation() {
    let checks = Cell::new(0);
    let step = |at, desk: &Fake<'_>| {
        if at == Step::WaitingForFocus {
            assert_eq!(desk.clipboard.get(), "original");
            assert_eq!(desk.keys.get(), 0);
            checks.set(checks.get() + 1);
            if checks.get() == 3 {
                desk.focus.set(true);
            }
        }
    };
    let desk = Fake::new(&step);
    desk.focus.set(false);
    assert_eq!(desk.run(), PasteStatus::Pasted);
    assert_eq!(checks.get(), 3);
    assert_eq!(desk.commits.get(), 1);
    assert_eq!(desk.clipboard.get(), "original");
}

#[test]
fn cancel_during_focus_wait_never_writes_or_retries_input() {
    let desk = Fake::new(&|step, desk| {
        assert_eq!(step, Step::WaitingForFocus);
        desk.gate.cancel();
        desk.focus.set(true);
    });
    desk.focus.set(false);
    assert_eq!(desk.run(), PasteStatus::Cancelled);
    assert_eq!(desk.keys.get(), 0);
    assert_eq!(desk.revision.get(), 0);
}

#[test]
fn focus_change_suppresses_the_next_key_and_keeps_the_old_clipboard() {
    let missing = Fake::new(&|step, _| assert_eq!(step, Step::WaitingForFocus));
    missing.focus.set(false);
    assert_eq!(
        missing.run(),
        PasteStatus::ResultWindow(FallbackReason::FocusChanged)
    );
    for changed_at in [Step::BeforeWrite, Step::WaitingForInput, Step::ModifierDown] {
        let hook = |step, desk: &Fake<'_>| {
            if step == changed_at {
                desk.focus.set(false);
            }
        };
        let desk = Fake::new(&hook);
        assert_eq!(
            desk.run(),
            PasteStatus::ResultWindow(FallbackReason::FocusChanged)
        );
        assert_eq!(
            desk.keys.get(),
            usize::from(changed_at == Step::ModifierDown)
        );
        assert_eq!(desk.clipboard.get(), "original");
    }
}

#[test]
fn even_an_identical_new_copy_prevents_the_next_key_and_is_not_restored_over() {
    for (changed_at, keys, outcome) in [
        (
            Step::WaitingForInput,
            0,
            PasteStatus::ResultWindow(FallbackReason::ClipboardChanged),
        ),
        (
            Step::ModifierDown,
            1,
            PasteStatus::ResultWindow(FallbackReason::ClipboardChanged),
        ),
        (Step::WaitingForRestore, 2, PasteStatus::Pasted),
    ] {
        let hook = |step, desk: &Fake<'_>| {
            if step == changed_at {
                desk.copy("dictation");
            }
        };
        let desk = Fake::new(&hook);
        assert_eq!(desk.run(), outcome);
        assert_eq!(desk.keys.get(), keys);
        assert_eq!(desk.clipboard.get(), "dictation");
    }
}

#[test]
fn failed_input_only_offers_manual_paste_when_the_result_is_still_available() {
    let owned = Fake::new(&|_, _| {});
    owned.clipboard.set("");
    owned.input_error.set(true);
    assert_eq!(owned.run(), PasteStatus::ClipboardOnly);
    assert_eq!(owned.clipboard.get(), "dictation");

    let saved = Fake::new(&|_, _| {});
    saved.input_error.set(true);
    assert_eq!(
        saved.run(),
        PasteStatus::ResultWindow(FallbackReason::InputFailed)
    );
    assert_eq!(saved.clipboard.get(), "original");

    let changed = Fake::new(&|step, desk| {
        if step == Step::ModifierDown {
            desk.copy("user");
        }
    });
    changed.input_error.set(true);
    assert_eq!(
        changed.run(),
        PasteStatus::ResultWindow(FallbackReason::InputFailed)
    );
    assert_eq!(changed.clipboard.get(), "user");
}

#[test]
fn failed_restore_does_not_report_success() {
    let desk = Fake::new(&|_, _| {});
    desk.restore_error.set(true);
    assert_eq!(
        desk.run(),
        PasteStatus::RestoreFailed {
            needs_result: false
        }
    );
    assert_eq!(desk.keys.get(), 2);
}

#[test]
fn failed_restore_after_focus_change_should_keep_the_text_available() {
    let desk = Fake::new(&|step, desk| {
        if step == Step::WaitingForInput {
            desk.focus.set(false);
        }
    });
    desk.restore_error.set(true);
    assert_eq!(
        desk.run(),
        PasteStatus::RestoreFailed { needs_result: true }
    );
    assert_eq!(desk.keys.get(), 0);
}
