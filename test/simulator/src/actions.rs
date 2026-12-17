// SPDX-License-Identifier: Apache-2.0

use serde::{Deserialize, Serialize, Serializer, ser::SerializeMap};
use std::cell::Cell;
use std::io::{self, Write};
use tracing::field::{Field, Visit};
use tracing_serde::SerdeMapVisitor;
use tracing_subscriber::{Layer, layer::Context};

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "event", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    Accept {},
    Reject {},
}

#[derive(Clone, Copy, Default)]
pub struct Prompt {
    pub orientation: bool,
    pub longtouch: bool,
    pub keyboard: bool,
    can_reject: bool,
}

thread_local! {
    static CURRENT: Cell<Option<Prompt>> = const { Cell::new(None) };
}

pub fn clear() {
    CURRENT.set(None);
}

impl Prompt {
    fn actions(self) -> &'static [&'static str] {
        if self.can_reject {
            &["accept", "reject"]
        } else {
            &["accept"]
        }
    }
}

impl Action {
    fn take_prompt(self) -> Option<Prompt> {
        if let Some(prompt) = CURRENT.get()
            && (prompt.can_reject || matches!(self, Self::Accept {}))
        {
            clear();
            return Some(prompt);
        }
        tracing::warn!("Action unavailable on current screen");
        None
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum InputEvent<T> {
    Action(Action),
    Gesture(T),
}

impl<T> InputEvent<T> {
    pub fn gesture(self, resolve: impl FnOnce(Action, Prompt) -> T) -> Option<T> {
        match self {
            Self::Action(action) => Some(resolve(action, action.take_prompt()?)),
            Self::Gesture(gesture) => Some(gesture),
        }
    }
}

#[derive(Default)]
struct ScreenFields {
    interactive: bool,
    prompt: Prompt,
    client_fields: Option<&'static [&'static str]>,
}

impl Visit for ScreenFields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "screen" {
            self.client_fields = match value {
                "orientation_ready" | "lockscreen" | "welcome" | "enter_string" | "menu"
                | "trinary_choice" => Some(&[]),
                "menu_item" => Some(&["text"]),
                "show_mnemonic" => Some(&["words"]),
                "quiz_mnemonic_word" => Some(&["choices"]),
                "confirm" => Some(&[
                    "id",
                    "title",
                    "body",
                    "value",
                    "index",
                    "count",
                    "role",
                    "coin",
                    "threshold",
                    "encoding",
                    "percent",
                    "basis",
                ]),
                "recipient" => Some(&["recipient", "amount", "self_transfer", "account"]),
                "total_fee" => Some(&["total", "fee"]),
                "swap" => Some(&["title", "from", "to"]),
                "status" => Some(&["id", "body", "success"]),
                _ => None,
            };
            self.prompt.orientation = value == "orientation_ready";
            self.prompt.can_reject =
                matches!(value, "confirm" | "recipient" | "total_fee" | "swap");
            self.interactive =
                self.prompt.orientation || self.prompt.can_reject || value == "enter_string";
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        match field.name() {
            "longtouch" => self.prompt.longtouch = value,
            "accept_only" => self.prompt.can_reject = !value,
            "can_cancel" => self.prompt.can_reject = value,
            "wordlist" if value => self.interactive = false,
            "pin" | "passphrase" if value => self.prompt.keyboard = true,
            _ => {}
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

struct ClientFields<'a, M: SerializeMap> {
    output: &'a mut SerdeMapVisitor<M>,
    names: &'static [&'static str],
}

impl<M: SerializeMap> Visit for ClientFields<'_, M> {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "screen" || self.names.contains(&field.name()) {
            self.output.record_str(field, value);
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        if self.names.contains(&field.name()) {
            self.output.record_bool(field, value);
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

struct Screen<'a> {
    event: &'a tracing::Event<'a>,
    client_fields: &'static [&'static str],
    actions: Option<&'static [&'static str]>,
}

impl Serialize for Screen<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("level", self.event.metadata().level().as_str())?;
        let mut output = SerdeMapVisitor::new(map);
        self.event.record(&mut ClientFields {
            output: &mut output,
            names: self.client_fields,
        });
        let mut map = output.take_serializer()?;
        if let Some(actions) = self.actions {
            map.serialize_entry("actions", actions)?;
        }
        map.end()
    }
}

pub struct ScreenLayer {
    pub quiet: bool,
}

impl<S: tracing::Subscriber> Layer<S> for ScreenLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut fields = ScreenFields::default();
        event.record(&mut fields);
        let prompt = fields.interactive.then_some(fields.prompt);
        CURRENT.set(prompt);
        if self.quiet {
            return;
        }
        let Some(client_fields) = fields.client_fields else {
            return;
        };
        let screen = Screen {
            event,
            client_fields,
            actions: prompt.map(Prompt::actions),
        };
        let mut out = io::stdout().lock();
        if serde_json::to_writer(&mut out, &screen).is_ok() {
            let _ = writeln!(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitbox_hal::ui::{ConfirmParams, log};
    use tracing_subscriber::prelude::*;

    #[test]
    fn test_actions_quiet() {
        let subscriber =
            tracing_subscriber::registry().with(ScreenLayer { quiet: true }.with_filter(
                tracing_subscriber::filter::filter_fn(|meta| meta.target() == log::TARGET),
            ));
        tracing::subscriber::with_default(subscriber, || {
            log::confirm(&ConfirmParams {
                accept_only: true,
                ..Default::default()
            });
            assert!(Action::Reject {}.take_prompt().is_none());
            assert!(Action::Accept {}.take_prompt().is_some());
            assert!(Action::Accept {}.take_prompt().is_none());

            log::total_fee("1 ETH", "0 ETH", true);
            log::status("Cancelled", false, &Default::default());
            assert!(Action::Reject {}.take_prompt().is_none());
        });
    }
}
