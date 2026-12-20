//! `Capturer` / `InputDriver` adapters over a shared [`PortalSession`].

use std::path::PathBuf;
use std::sync::Arc;

use glide_capture::{CaptureError, Capturer, Frame, Screen};
use glide_core::Action;
use glide_input::{to_portal_cmds, InputDriver, InputError};

use crate::{PortalError, PortalSession, SessionMode};

/// Physical frame pixels per portal-stream unit.
fn scale_of(frame_w: u32, stream_w: u32) -> f32 {
    if stream_w == 0 {
        1.0
    } else {
        frame_w as f32 / stream_w as f32
    }
}

/// Screen capture from the portal's PipeWire stream.
pub struct PortalCapturer {
    session: Arc<PortalSession>,
}

impl Capturer for PortalCapturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        let (w, h, rgba) = self
            .session
            .latest_frame()
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        let (stream_w, _) = self.session.stream_size();
        Ok(Screen {
            frame: Frame::new(w, h, rgba)?,
            origin_x: 0,
            origin_y: 0,
            scale_factor: scale_of(w, stream_w),
        })
    }
}

/// Pointer/keyboard input through the portal's RemoteDesktop interface.
pub struct PortalDriver {
    session: Arc<PortalSession>,
}

impl InputDriver for PortalDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError> {
        let cmds = to_portal_cmds(action)?;
        self.session
            .run(cmds)
            .map_err(|e| InputError::Backend(e.to_string()))
    }

    fn input_space(&self) -> Option<(u32, u32)> {
        Some(self.session.stream_size())
    }
}

/// Opens one portal session (one consent dialog) and returns both halves. In
/// [`SessionMode::CaptureOnly`] the driver refuses every action.
pub fn open_portal(
    mode: SessionMode,
    restore_token_file: Option<PathBuf>,
) -> Result<(PortalCapturer, PortalDriver), PortalError> {
    let session = PortalSession::open(mode, restore_token_file)?;
    Ok((
        PortalCapturer {
            session: session.clone(),
        },
        PortalDriver { session },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_frame_over_stream() {
        assert_eq!(scale_of(3840, 1920), 2.0);
        assert_eq!(scale_of(1920, 1920), 1.0);
    }

    #[test]
    fn scale_guards_zero_stream() {
        assert_eq!(scale_of(1920, 0), 1.0);
    }
}
