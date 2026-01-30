use std::fmt::Display;

pub enum CommandType {
    Shell,
    Python,
}
impl Display for CommandType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandType::Shell => write!(f, "$"),
            CommandType::Python => write!(f, "@"),
        }
    }
}