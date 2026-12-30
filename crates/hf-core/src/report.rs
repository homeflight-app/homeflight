//! Where the engine's lines go: a shell implements this to print them.

/// The output of the engine: progress lines and the command's answer.
pub trait Report: Send + Sync {
    /// A line of progress, or a question's context.
    fn say(&self, line: &str);

    /// The command's answer: `value` as JSON, or `text` for people.
    fn result(&self, value: &serde_json::Value, text: &str);
}

/// For the service, which has no one to print to.
pub(crate) struct Silent;

impl Report for Silent {
    fn say(&self, _line: &str) {}

    fn result(&self, _value: &serde_json::Value, _text: &str) {}
}
