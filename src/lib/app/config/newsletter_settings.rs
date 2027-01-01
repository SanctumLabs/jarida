use crate::domain::newsletter::values::restore_window::RestoreWindow;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Rules for Newsletters.
#[derive(Debug, Deserialize, Clone)]
pub struct NewsletterSettings {
    /// How many days after it is Deleted a Newsletter can be Restored.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub restore_window_days: u32,
    /// Whether this instance runs the worker that purges Newsletters whose Restore Window has
    /// passed and Closes their Subscriptions. If it is off on every instance, that happens only
    /// when someone claims the Newsletter's name or Slug.
    pub purge_enabled: bool,
}

/// The longest Restore Window the server accepts, in days: ten years. Anything longer is
/// taken for a mistake in the configuration.
const MAX_RESTORE_WINDOW_DAYS: u32 = 3650;

impl NewsletterSettings {
    /// The Restore Window.
    ///
    /// # Errors
    /// Returns an error if `restore_window_days` is 0 or more than [MAX_RESTORE_WINDOW_DAYS].
    pub fn restore_window(&self) -> anyhow::Result<RestoreWindow> {
        if self.restore_window_days > MAX_RESTORE_WINDOW_DAYS {
            anyhow::bail!(
                "newsletters.restore_window_days: restore window must be at most \
                 {MAX_RESTORE_WINDOW_DAYS} days, got {}",
                self.restore_window_days
            );
        }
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
            purge_enabled: true,
        };

        assert!(window(0).restore_window().is_err());
        assert!(window(1).restore_window().is_ok());
        assert!(window(30).restore_window().is_ok());
    }

    /// A window of ten years is plenty; a larger one is a typo, and would once have panicked.
    #[test]
    fn the_restore_window_is_at_most_ten_years() {
        let window = |days| NewsletterSettings {
            restore_window_days: days,
            purge_enabled: true,
        };

        assert!(window(3650).restore_window().is_ok());
        let error = window(3651).restore_window().unwrap_err().to_string();
        assert!(error.contains("restore_window_days"), "{error}");
        assert!(error.contains("3650"), "{error}");
        assert!(window(u32::MAX).restore_window().is_err());
    }
}
