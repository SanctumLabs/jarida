/// Supported execution environments for the application.
pub enum Environment {
    Local,
    Docker,
    Production,
}

impl Environment {
    /// Returns the environment name as a string slice.
    pub fn as_str(&self) -> &'static str {
        match self {
            Environment::Local => "local",
            Environment::Docker => "docker",
            Environment::Production => "production",
        }
    }
}

impl TryFrom<String> for Environment {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.to_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "docker" => Ok(Self::Docker),
            "production" => Ok(Self::Production),
            other => Err(format!(
                "{} is not a supported environment. \
                Use either 'local', 'docker' or 'production'.",
                other
            )),
        }
    }
}
