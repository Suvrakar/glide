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
