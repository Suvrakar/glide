use crate::{InputDriver, InputError};
use glide_core::Action;

/// Records actions instead of executing them. Used for tests and `--dry-run`.
#[derive(Debug, Default)]
pub struct RecordingDriver {
    pub performed: Vec<Action>,
}

impl RecordingDriver {
    pub fn new() -> Self {
        Self::default()
    }
}

impl InputDriver for RecordingDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError> {
        self.performed.push(action.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_actions_in_order() {
        let mut d = RecordingDriver::new();
        d.perform(&Action::Type { text: "a".into() }).unwrap();
        d.perform(&Action::Wait { ms: 1 }).unwrap();
        assert_eq!(
            d.performed,
            vec![Action::Type { text: "a".into() }, Action::Wait { ms: 1 }]
        );
    }
}
