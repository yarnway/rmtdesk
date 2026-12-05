use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::invite::parse_invite_text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectionField {
    Device,
    Code,
}

#[derive(Default)]
pub(crate) struct ConnectionForm {
    pub id: String,
    pub code: String,
    pub reveal_code: bool,
    pub focus_code: bool,
    pub error: Option<String>,
    pub error_field: Option<ConnectionField>,
    pub scroll_to_error: bool,
    last_valid_id: Option<DeviceId>,
}

impl ConnectionForm {
    pub fn normalize_id(&mut self) -> Option<DeviceId> {
        if let Some((id, code)) = parse_invite_text(&self.id) {
            self.set_invite(id, code);
            return Some(id);
        }
        let id = DeviceId::parse_flexible(&self.id).ok()?;
        self.set_device(id);
        Some(id)
    }

    pub fn set_device(&mut self, id: DeviceId) {
        if self.last_valid_id != Some(id) {
            self.clear_code();
            self.last_valid_id = Some(id);
        }
        let grouped = id.to_grouped();
        if self.id != grouped {
            self.id = grouped;
        }
        self.error = None;
    }

    pub fn set_invite(&mut self, id: DeviceId, code: String) {
        self.set_device(id);
        self.code = code;
        self.reveal_code = false;
    }

    pub fn clear_code(&mut self) {
        self.code.clear();
        self.reveal_code = false;
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
        self.error_field = None;
        self.scroll_to_error = true;
    }

    pub fn set_field_error(&mut self, field: ConnectionField, message: &str) {
        self.set_error(message);
        self.error_field = Some(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasting_an_invitation_fills_both_fields_and_hides_the_code() {
        let mut form = ConnectionForm {
            id: "RMTDesk 482 917 305 12345678".into(),
            reveal_code: true,
            ..ConnectionForm::default()
        };
        assert!(form.normalize_id().is_some());
        assert_eq!(form.id, "482 917 305");
        assert_eq!(form.code, "12345678");
        assert!(!form.reveal_code);
    }

    #[test]
    fn formatting_the_same_device_preserves_the_code_and_switching_clears_it() {
        let mut form = ConnectionForm {
            id: "482917305".into(),
            ..ConnectionForm::default()
        };
        form.normalize_id();
        form.code = "12345678".into();
        form.id = "482-917-305".into();
        form.normalize_id();
        assert_eq!(form.code, "12345678");
        form.id = "482917306".into();
        form.normalize_id();
        assert!(form.code.is_empty());
    }
}
