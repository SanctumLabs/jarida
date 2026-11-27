use serde::Serialize;

/// A fixed sentence for the client, for an answer that carries nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageResponseDto {
    message: &'static str,
}

impl MessageResponseDto {
    pub fn new(message: &'static str) -> Self {
        Self { message }
    }
}
