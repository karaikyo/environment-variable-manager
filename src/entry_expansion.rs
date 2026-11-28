//! Read-only expansion of a value entry against saved variables.

use crate::{same_name, select_variable, valid_name, Application, Scope, Variable};
use std::{
    collections::{HashMap, HashSet},
    ptr,
    ptr::null_mut,
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::MAX_PATH,
    Globalization::lstrlenW,
    System::{Com::CoTaskMemFree, SystemInformation::GetSystemWindowsDirectoryW},
    UI::Shell::{FOLDERID_Profile, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY},
};

const MAX_DEPTH: usize = 32;
const MAX_REFERENCES: usize = 2048;
const MAX_INPUT_BYTES: usize = 1024 * 1024;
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

    /// Read the Windows installation and the main process user's profile paths.
    pub fn windows() -> Self {
        Self::new(system_windows_directory(), current_user_profile())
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
        self.preview_source()
            .expanded_entry(scope, None, raw, builtins)
    }

    /// Preview an entry with the context of its selected variable.
    pub fn expanded_selected_entry(
        &self,
        scope: Scope,
        name: &str,
        raw: &str,
        builtins: &Builtins,
    ) -> Preview {
        self.preview_source()
            .expanded_entry(scope, Some(name), raw, builtins)
    }

    pub(crate) fn preview_snapshot(&self) -> SavedEntryPreview {
        let mut preview = self.preview_source();
        preview.lists = Some(SavedLists::classify(&preview.values));
        preview
    }

    fn preview_source(&self) -> SavedEntryPreview {
        SavedEntryPreview {
            values: self.variables.clone(),
            lists: None,
            user_unavailable: self.scope_error(Scope::User).is_some(),
            system_unavailable: self.scope_error(Scope::System).is_some(),
        }
    }
}

#[derive(Default)]
struct SavedLists {
    user: HashSet<String>,
    system: HashSet<String>,
}

impl SavedLists {
    fn classify(values: &[Variable]) -> Self {
        let mut lists = Self::default();
        for value in values.iter().filter(|value| {
            !value.name.eq_ignore_ascii_case("PATH") && value.has_multiple_entries()
        }) {
            match value.scope {
                Scope::User => &mut lists.user,
                Scope::System => &mut lists.system,
            }
            .insert(value.name.clone());
        }
        lists
    }

    fn contains(&self, value: &Variable) -> bool {
        match value.scope {
            Scope::User => &self.user,
            Scope::System => &self.system,
        }
        .contains(&value.name)
    }
}

/// Keep the last observed saved values available while the worker obtains new ones.
pub(crate) struct SavedEntryPreview {
    values: Arc<Vec<Variable>>,
    // The desktop gets prepared metadata. Standalone queries classify only
    // values reached by the requested entry.
    lists: Option<SavedLists>,
    user_unavailable: bool,
    system_unavailable: bool,
}
impl SavedEntryPreview {
    pub(crate) fn expanded_entry(
        &self,
        scope: Scope,
        owner: Option<&str>,
        raw: &str,
        builtins: &Builtins,
    ) -> Preview {
        if !raw.contains('%') {
            return Preview {
                text: raw.to_owned(),
                incomplete: false,
                limit_reached: false,
            };
        }
        let mut expansion = Expansion {
            saved: self,
            scope,
            builtins,
            active: Vec::new(),
            owner,
            queried_lists: HashMap::new(),
            remaining_references: MAX_REFERENCES,
            remaining_input_bytes: MAX_INPUT_BYTES,
            output: String::new(),
            incomplete: false,
        };
        match expansion.expand(raw) {
            Ok(()) => Preview {
                text: expansion.output,
                incomplete: expansion.incomplete,
                limit_reached: false,
            },
            Err(stop) => Preview {
                text: raw.to_owned(),
                incomplete: true,
                limit_reached: matches!(stop, ExpansionStop::Limit),
            },
        }
    }
}

enum ExpansionStop {
    Limit,
    OwnerCycle,
}

struct Expansion<'a> {
    saved: &'a SavedEntryPreview,
    scope: Scope,
    builtins: &'a Builtins,
    active: Vec<&'a Variable>,
    owner: Option<&'a str>,
    queried_lists: HashMap<*const Variable, bool>,
    remaining_references: usize,
    remaining_input_bytes: usize,
    output: String,
    incomplete: bool,
}

impl<'a> Expansion<'a> {
    fn expand(&mut self, mut input: &str) -> Result<(), ExpansionStop> {
        while let Some((prefix, tail)) = input.split_once('%') {
            self.push(prefix)?;
            let Some((name, rest)) = tail.split_once('%') else {
                return self.push(&input[prefix.len()..]);
            };
            if !valid_name(name) {
                // A literal percent must not consume the start of a later reference.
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

    fn expand_reference(&mut self, name: &str, token: &str) -> Result<(), ExpansionStop> {
        self.remaining_references = self
            .remaining_references
            .checked_sub(1)
            .ok_or(ExpansionStop::Limit)?;
        if name.eq_ignore_ascii_case("PATH") {
            return self.push(token);
        }

        match self.saved_value(name) {
            Ok(Some(value)) => {
                let is_list = match &self.saved.lists {
                    Some(lists) => lists.contains(value),
                    None => *self
                        .queried_lists
                        .entry(ptr::from_ref(value))
                        .or_insert_with(|| value.has_multiple_entries()),
                };
                if is_list {
                    return self.push(token);
                }
                if let Some(start) = self
                    .active
                    .iter()
                    .position(|active| ptr::eq(*active, value))
                {
                    if self.active[start..]
                        .iter()
                        .any(|active| self.is_owner(active))
                    {
                        return Err(ExpansionStop::OwnerCycle);
                    }
                    return self.leave_literal(token);
                }
                // Bound decoding independently of the output. A large saved
                // value can expand to almost nothing.
                let input_bytes = if matches!(value.registry_type, 1 | 2) {
                    value.bytes.len()
                } else {
                    0
                };
                let remaining_input_bytes = self
                    .remaining_input_bytes
                    .checked_sub(input_bytes)
                    .ok_or(ExpansionStop::Limit)?;
                let raw = value.raw_text();
                self.remaining_input_bytes = remaining_input_bytes;
                let Some(raw) = raw else {
                    return self.leave_literal(token);
                };
                if self.active.len() >= MAX_DEPTH {
                    return Err(ExpansionStop::Limit);
                }
                self.active.push(value);
                let start = self.output.len();
                let result = self.expand(&raw);
                self.active.pop();
                match result {
                    Err(ExpansionStop::OwnerCycle) if self.is_owner(value) => {
                        self.output.truncate(start);
                        self.leave_literal(token)
                    }
                    other => other,
                }
            }
            Ok(None) => match self.builtins.get(name) {
                Some(path) => self.push(path),
                None => self.leave_literal(token),
            },
            Err(()) => self.leave_literal(token),
        }
    }

    fn is_owner(&self, value: &Variable) -> bool {
        value.scope == self.scope
            && self
                .owner
                .is_some_and(|owner| same_name(owner, &value.name))
    }

    fn saved_value(&self, name: &str) -> Result<Option<&'a Variable>, ()> {
        if self.scope == Scope::User {
            if self.saved.user_unavailable {
                return Err(());
            }
            if let Some(value) = select_variable(&self.saved.values, Scope::User, name) {
                return Ok(Some(value));
            }
        }
        if self.saved.system_unavailable {
            return Err(());
        }
        Ok(select_variable(&self.saved.values, Scope::System, name))
    }

    fn leave_literal(&mut self, token: &str) -> Result<(), ExpansionStop> {
        self.incomplete = true;
        self.push(token)
    }

    fn push(&mut self, text: &str) -> Result<(), ExpansionStop> {
        if text.len() > MAX_OUTPUT_BYTES - self.output.len() {
            return Err(ExpansionStop::Limit);
        }
        self.output.push_str(text);
        Ok(())
    }
}

fn system_windows_directory() -> Option<String> {
    let mut buffer = vec![0u16; MAX_PATH as usize];
    let mut length =
        unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length >= buffer.len() {
        buffer.resize(length + 1, 0);
        length = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) }
            as usize;
    }

    if length == 0 || length >= buffer.len() {
        return None;
    }
    String::from_utf16(&buffer[..length]).ok()
}

fn current_user_profile() -> Option<String> {
    let mut path = null_mut();
    // A null token retrieves the current user's known folder. The desktop calls
    // this in the main process, independently of the elevated Save helper.
    let result = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_Profile,
            KF_FLAG_DONT_VERIFY as u32,
            null_mut(),
            &mut path,
        )
    };
    let profile = if result >= 0 && !path.is_null() {
        // The known-folder API returns a NUL-terminated UTF-16 path.
        let length = unsafe { lstrlenW(path) } as usize;
        let units = unsafe { std::slice::from_raw_parts(path, length) };
        String::from_utf16(units)
            .ok()
            .filter(|value| !value.is_empty())
    } else {
        None
    };
    // The API assigns ownership even on failure. Freeing a null pointer is valid.
    unsafe { CoTaskMemFree(path.cast()) };
    profile
}
