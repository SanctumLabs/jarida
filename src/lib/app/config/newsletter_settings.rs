use crate::domain::newsletter::values::restore_window::RestoreWindow;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Rules for Newsletters.
#[derive(Debug, Deserialize, Clone)]
pub struct NewsletterSettings {
    /// How many days after it is Deleted a Newsletter can be Restored.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub restore_window_days: u32,
}

impl NewsletterSettings {
    /// The Restore Window.
    ///
    /// # Errors
    /// Returns an error if `restore_window_days` is 0.
    pub fn restore_window(&self) -> anyhow::Result<RestoreWindow> {
        RestoreWindow::from_days(self.restore_window_days)
            .map_err(|e| anyhow::anyhow!("newsletters.restore_window_days: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::NewsletterSettings;

    #[test]
    fn the_restore_window_is_at_least_a_day() {
        let window = |days| NewsletterSettings {
            restore_window_days: days,
        };

        assert!(window(0).restore_window().is_err());
        assert!(window(1).restore_window().is_ok());
        assert!(window(30).restore_window().is_ok());
    }
}
