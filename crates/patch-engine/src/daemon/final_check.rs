//! Not available in this build.

use super::*;

pub(super) fn request_style_replan() {}

pub(super) fn report_feedback(s: &Shared, _report: &Value, _reports: &[patch_ai::mix::Reported]) {
    s.feedback.lock().unwrap().take();
}
