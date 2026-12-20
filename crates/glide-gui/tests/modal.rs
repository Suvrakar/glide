//! Headless egui test of the confirmation dialog: keys never allow.
use eframe::egui::{self, Event, Key, Modifiers, RawInput};
use glide_gui::confirm_modal;
use std::time::{Duration, Instant};

fn key(k: Key) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// Runs a few frames with `events` in the last one; returns the last answer.
fn answer_with(events: Vec<Event>) -> Option<bool> {
    let ctx = egui::Context::default();
    let shown = Instant::now() - Duration::from_secs(5);
    let q = "Enter can submit forms\n   action: {\"type\":\"key\",\"combo\":\"enter\"}\n   model says: allow me";
    let mut last = None;
    for frame in 0..3 {
        let input = RawInput {
            events: if frame == 2 { events.clone() } else { vec![] },
            ..RawInput::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            last = confirm_modal(ui.ctx(), q, shown);
        });
    }
    last
}

#[test]
fn no_input_leaves_the_question_open() {
    assert_eq!(answer_with(vec![]), None);
}

#[test]
fn enter_and_escape_deny() {
    assert_eq!(answer_with(vec![key(Key::Enter)]), Some(false));
    assert_eq!(answer_with(vec![key(Key::Escape)]), Some(false));
}

#[test]
fn space_and_tab_never_allow() {
    assert_eq!(answer_with(vec![key(Key::Tab), key(Key::Space)]), None);
    assert_eq!(
        answer_with(vec![
            key(Key::Tab),
            key(Key::Tab),
            key(Key::Space),
            key(Key::Enter)
        ]),
        Some(false)
    );
}

#[test]
fn modal_keys_are_consumed() {
    let mut input = egui::InputState::default();
    input.events = vec![key(Key::Space), key(Key::A), key(Key::Enter)];
    assert!(glide_gui::take_modal_keys(&mut input));
    assert_eq!(input.events, vec![key(Key::A)]);
}

/// Clicks Allow with the primary button; returns every frame's answer.
fn click_allow(shown: Instant) -> Vec<Option<bool>> {
    let ctx = egui::Context::default();
    let q = "risky\n   action: {}";
    let mut answers = Vec::new();
    let mut frame = |events: Vec<Event>| {
        let input = RawInput {
            events,
            ..RawInput::default()
        };
        let mut a = None;
        let _ = ctx.run_ui(input, |ui| a = confirm_modal(ui.ctx(), q, shown));
        answers.push(a);
    };
    frame(vec![]);
    frame(vec![]);
    let rect: egui::Rect = ctx
        .data(|d| d.get_temp(egui::Id::new(glide_gui::ALLOW_RECT_ID)))
        .expect("Allow was drawn");
    let pos = rect.center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(pos)]);
    frame(vec![button(true)]);
    frame(vec![button(false)]);
    frame(vec![]);
    answers
}

#[test]
fn a_primary_click_after_the_delay_allows() {
    let answers = click_allow(Instant::now() - Duration::from_secs(5));
    assert!(answers.contains(&Some(true)), "{answers:?}");
    assert!(!answers.contains(&Some(false)), "{answers:?}");
}

#[test]
fn a_click_before_the_delay_does_nothing() {
    // Shown "in the future": `elapsed()` saturates to zero, so the delay can
    // never have passed, however slow the test machine is.
    let answers = click_allow(Instant::now() + Duration::from_secs(3600));
    assert!(answers.iter().all(|a| a.is_none()), "{answers:?}");
}
