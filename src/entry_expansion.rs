//! Read-only expansion of a value entry against saved variables.

use crate::{same_name, Application, Scope, Variable};

const MAX_DEPTH: usize = 32;
const MAX_REFERENCES: usize = 2048;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub struct Builtins {
    system_root: Option<String>,
    user_profile: Option<String>,
}

impl Builtins {
    pub fn new(system_root: Option<String>, user_profile: Option<String>) -> Self {
        Self {
            system_root,
            user_profile,
        }
    }

    fn get(&self, name: &str) -> Option<&str> {
        if name.eq_ignore_ascii_case("SystemRoot") {
            self.system_root.as_deref()
        } else if name.eq_ignore_ascii_case("USERPROFILE") {
            self.user_profile.as_deref()
        } else {
            None
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Preview {
    pub text: String,
    pub incomplete: bool,
    pub limit_reached: bool,
}

impl Application {
    /// Expand a raw value entry for display using the latest observed saved values.
    pub fn expanded_entry(&self, scope: Scope, raw: &str, builtins: &Builtins) -> Preview {
        if !raw.contains('%') {
            return Preview {
                text: raw.to_owned(),
                incomplete: false,
                limit_reached: false,
            };
        }
        let mut expansion = Expansion {
            app: self,
            scope,
            builtins,
            active: Vec::new(),
            remaining_references: MAX_REFERENCES,
            output: String::new(),
            incomplete: false,
        };
        match expansion.expand(raw) {
            Ok(()) => Preview {
                text: expansion.output,
                incomplete: expansion.incomplete,
                limit_reached: false,
            },
            Err(LimitReached) => Preview {
                text: raw.to_owned(),
                incomplete: true,
                limit_reached: true,
            },
        }
    }
}

struct LimitReached;

struct Expansion<'a> {
    app: &'a Application,
    scope: Scope,
    builtins: &'a Builtins,
    active: Vec<String>,
    remaining_references: usize,
    output: String,
    incomplete: bool,
}

impl Expansion<'_> {
    fn expand(&mut self, mut input: &str) -> Result<(), LimitReached> {
        while let Some((prefix, tail)) = input.split_once('%') {
            self.push(prefix)?;
            let Some((name, rest)) = tail.split_once('%') else {
                return self.push(&input[prefix.len()..]);
            };
            if name.is_empty() {
                self.push("%")?;
                input = tail;
                continue;
            }

            let token = &input[prefix.len()..prefix.len() + name.len() + 2];
            self.expand_reference(name, token)?;
            input = rest;
        }
        self.push(input)
    }

    fn expand_reference(&mut self, name: &str, token: &str) -> Result<(), LimitReached> {
        self.remaining_references = self
            .remaining_references
            .checked_sub(1)
            .ok_or(LimitReached)?;
        if self.active.iter().any(|active| same_name(active, name)) {
            return self.leave_literal(token);
        }

        match self.saved_value(name) {
            Ok(Some(value)) => {
                let Some(raw) = value.raw_text() else {
                    return self.leave_literal(token);
                };
                if self.active.len() >= MAX_DEPTH {
                    return Err(LimitReached);
                }
                self.active.push(name.to_owned());
                let result = self.expand(&raw);
                self.active.pop();
                result
            }
            Ok(None) => match self.builtins.get(name) {
                Some(path) => self.push(path),
                None => self.leave_literal(token),
            },
            Err(()) => self.leave_literal(token),
        }
    }

    fn saved_value(&self, name: &str) -> Result<Option<&Variable>, ()> {
        if self.scope == Scope::User {
            if self.app.scope_error(Scope::User).is_some() {
                return Err(());
            }
            if let Some(value) = self.app.select(Scope::User, name) {
                return Ok(Some(value));
            }
        }
        if self.app.scope_error(Scope::System).is_some() {
            return Err(());
        }
        Ok(self.app.select(Scope::System, name))
    }

    fn leave_literal(&mut self, token: &str) -> Result<(), LimitReached> {
        self.incomplete = true;
        self.push(token)
    }

    fn push(&mut self, text: &str) -> Result<(), LimitReached> {
        if text.len() > MAX_OUTPUT_BYTES - self.output.len() {
            return Err(LimitReached);
        }
        self.output.push_str(text);
        Ok(())
    }
}
