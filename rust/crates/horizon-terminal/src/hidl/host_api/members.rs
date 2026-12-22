//! Members an application adds to the terminal object of the plugins it hosts, the way C# `TerminalHostOptions.Api` and
//! `ApiFunctions` do: Hex's `file`, `workspace`, `problem` and `clear_problems` are not the terminal's but its own.
//!
//! What a plugin can reach this way is exactly what the application writes. A member is a name, how many arguments it
//! takes at most and a line of help, all given up front; it is called with the name of the plugin that calls (empty for
//! the application's own call) and the arguments, and answers with a value or a [`HostError`]. It is given nothing of
//! the host: no panel, no commands, no other plugin, so it cannot be used to get past what the terminal object allows,
//! and an application that wants a plugin to be refused something refuses it here by the plugin's name.

use horizon_hidl::Value;

use super::error::HostError;
use super::spec::{self, ApiFunction};

/// What answers the calls on the members an application added.
pub trait HostMembers {
    /// A call on one of the members. `plugin` is the folder name of the plugin that calls, empty when the application
    /// calls it itself.
    fn call(&mut self, plugin: &str, member: &str, args: &[Value]) -> Result<Value, HostError>;
}

impl<F> HostMembers for F
where
    F: FnMut(&str, &str, &[Value]) -> Result<Value, HostError>,
{
    fn call(&mut self, plugin: &str, member: &str, args: &[Value]) -> Result<Value, HostError> {
        self(plugin, member, args)
    }
}

/// Members added together with what answers for them.
pub(super) struct MemberSet {
    pub functions: Vec<ApiFunction>,
    pub handler: Box<dyn HostMembers>,
}

/// The most arguments a member may take, the same as the terminal's own are held to.
const MOST_ARGUMENTS: usize = 16;

/// Whether a set of members may be added next to the ones there are: names a plugin can write as functions, none the
/// terminal object has already, none twice.
pub(super) fn check(existing: &[MemberSet], functions: &[ApiFunction]) -> Result<(), HostError> {
    for (at, function) in functions.iter().enumerate() {
        let name = function.name;
        let word = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && !name.starts_with("__");
        if !word {
            return Err(HostError::bad(format!(
                "{name} is not a name a plugin can call, lower case words with underscores."
            )));
        }
        if spec::function(name).is_some() || spec::CONSTANTS.iter().any(|(constant, _)| *constant == name) {
            return Err(HostError::bad(format!(
                "{name} is a member of the terminal object already and is not replaced."
            )));
        }
        if function.arity > MOST_ARGUMENTS {
            return Err(HostError::bad(format!(
                "{name} takes {} arguments, {MOST_ARGUMENTS} at the most.",
                function.arity
            )));
        }
        let twice = functions[..at].iter().any(|other| other.name == name)
            || existing
                .iter()
                .any(|set| set.functions.iter().any(|other| other.name == name));
        if twice {
            return Err(HostError::bad(format!("{name} is added twice.")));
        }
    }
    Ok(())
}

/// A call on a member that is not the terminal's own, `Unknown` when no application added it.
pub(super) fn call(
    sets: &mut [MemberSet],
    plugin: &str,
    member: &str,
    values: &[Value],
) -> Result<Value, HostError> {
    for set in sets {
        let Some(function) = set.functions.iter().find(|f| f.name == member) else {
            continue;
        };
        if values.len() > function.arity {
            return Err(HostError::bad(format!(
                "{member} takes at most {} arguments, not {}.",
                function.arity,
                values.len()
            )));
        }
        return set.handler.call(plugin, member, values);
    }
    Err(HostError::Unknown(format!(
        "the terminal object has no function called {member}."
    )))
}
